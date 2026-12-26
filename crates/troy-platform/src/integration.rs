use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
#[cfg(not(windows))]
use std::time::Duration;

use troy_model::MotionPreset;

use crate::safety::TargetOs;
use crate::storage_ops::is_cloud_placeholder_metadata;

pub const MAX_TEXT_PREVIEW_BYTES: usize = 16 * 1024;
#[cfg(not(windows))]
const CHILD_WAIT_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileManagerCommandSpec {
    pub program: String,
    pub args: Vec<String>,
}

fn is_windows_style_path_bytes(bytes: &[u8]) -> bool {
    (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\')
        || (bytes.len() >= 2 && bytes[0] == b'\\' && bytes[1] == b'\\')
}

#[must_use]
pub fn percent_encode_file_uri(path: &Path) -> String {
    let raw_bytes: Vec<u8> = {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            path.as_os_str().as_bytes().to_vec()
        }
        #[cfg(not(unix))]
        {
            path.to_string_lossy().as_bytes().to_vec()
        }
    };

    let convert_backslash = is_windows_style_path_bytes(&raw_bytes);
    let mut out = String::from("file://");
    if !raw_bytes.starts_with(b"/") && !(convert_backslash && raw_bytes.starts_with(b"\\\\")) {
        out.push('/');
    }
    for &raw_byte in &raw_bytes {
        let byte = if convert_backslash && raw_byte == b'\\' {
            b'/'
        } else {
            raw_byte
        };
        let keep = byte.is_ascii_alphanumeric()
            || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~' | b':');
        if keep {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

#[must_use]
pub fn build_reveal_command(path: &Path, os: TargetOs) -> FileManagerCommandSpec {
    match os {
        TargetOs::Windows => {
            let cleaned = troy_model::path_norm::strip_windows_verbatim_prefix(&path.to_string_lossy())
                .unwrap_or_else(|_| path.to_string_lossy().into_owned());
            FileManagerCommandSpec {
                program: "explorer.exe".to_string(),
                args: vec!["/select,".to_string(), cleaned],
            }
        }
        TargetOs::Linux => {
            let uri = percent_encode_file_uri(path);
            FileManagerCommandSpec {
                program: "dbus-send".to_string(),
                args: vec![
                    "--session".to_string(),
                    "--dest=org.freedesktop.FileManager1".to_string(),
                    "--type=method_call".to_string(),
                    "/org/freedesktop/FileManager1".to_string(),
                    "org.freedesktop.FileManager1.ShowItems".to_string(),
                    format!("array:string:{uri}"),
                    "string:".to_string(),
                ],
            }
        }
    }
}

pub trait FileManagerBridge: Send + Sync {
    fn reveal_in_file_manager(&self, path: &Path) -> Result<(), String>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct OsFileManagerBridge;

impl FileManagerBridge for OsFileManagerBridge {
    fn reveal_in_file_manager(&self, path: &Path) -> Result<(), String> {
        #[cfg(windows)]
        {
            if reveal_windows_shell_api(path).is_ok() {
                return Ok(());
            }
            let spec = build_reveal_command(path, TargetOs::Windows);
            Command::new(&spec.program)
                .args(&spec.args)
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("failed to launch {}: {e}", spec.program))
        }
        #[cfg(not(windows))]
        {
            let spec = build_reveal_command(path, TargetOs::Linux);
            let mut child = Command::new(&spec.program)
                .args(&spec.args)
                .spawn()
                .map_err(|e| format!("failed to launch {}: {e}", spec.program))?;
            wait_child_with_timeout(&mut child, CHILD_WAIT_TIMEOUT)
                .map_err(|e| format!("{} failed: {e}", spec.program))
        }
    }
}

#[cfg(windows)]
fn reveal_windows_shell_api(path: &Path) -> Result<(), String> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const COINIT_DISABLE_OLE1DDE: u32 = 0x4;

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> i32;
        fn CoUninitialize();
    }

    #[link(name = "shell32")]
    extern "system" {
        fn ILCreateFromPathW(psz_path: *const u16) -> *mut c_void;
        fn ILFree(pidl: *mut c_void);
        fn SHOpenFolderAndSelectItems(
            pidl_folder: *const c_void,
            cidl: u32,
            apidl: *const *const c_void,
            dw_flags: u32,
        ) -> i32;
    }

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct PidlGuard(*mut c_void);
    impl Drop for PidlGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { ILFree(self.0) };
            }
        }
    }

    let cleaned = troy_model::path_norm::strip_windows_verbatim_prefix(&path.to_string_lossy())
        .unwrap_or_else(|_| path.to_string_lossy().into_owned());
    let wide: Vec<u16> = Path::new(&cleaned)
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let hr_init = unsafe {
        CoInitializeEx(
            ptr::null_mut(),
            COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
        )
    };
    let _com = ComGuard(hr_init == 0 || hr_init == 1);

    let pidl = unsafe { ILCreateFromPathW(wide.as_ptr()) };
    if pidl.is_null() {
        return Err("ILCreateFromPathW returned null".to_string());
    }
    let _pidl_guard = PidlGuard(pidl);

    let hr = unsafe { SHOpenFolderAndSelectItems(pidl, 0, ptr::null(), 0) };
    if hr >= 0 {
        Ok(())
    } else {
        Err(format!("SHOpenFolderAndSelectItems failed: 0x{:08X}", hr as u32))
    }
}

#[cfg(not(windows))]
fn wait_child_with_timeout(
    child: &mut std::process::Child,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                return Err(format!("exited with status {status}"));
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("timed out waiting for child process".to_string());
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[derive(Debug, Default)]
pub struct MockFileManagerBridge {
    revealed: Mutex<Vec<PathBuf>>,
    forced_error: Mutex<Option<String>>,
}

impl MockFileManagerBridge {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_error(&self, message: impl Into<String>) {
        if let Ok(mut err) = self.forced_error.lock() {
            *err = Some(message.into());
        }
    }

    #[must_use]
    pub fn revealed_paths(&self) -> Vec<PathBuf> {
        self.revealed.lock().map(|v| v.clone()).unwrap_or_default()
    }
}

impl FileManagerBridge for MockFileManagerBridge {
    fn reveal_in_file_manager(&self, path: &Path) -> Result<(), String> {
        if let Ok(err) = self.forced_error.lock() {
            if let Some(msg) = err.as_ref() {
                return Err(msg.clone());
            }
        }
        if let Ok(mut list) = self.revealed.lock() {
            list.push(path.to_path_buf());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewKind {
    TextSnippet(String),
    ImageInfo {
        width: u32,
        height: u32,
        format: String,
    },
    MetadataOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewContent {
    pub path: PathBuf,
    pub title: String,
    pub size_bytes: u64,
    pub mime_hint: String,
    pub kind: PreviewKind,
}

pub trait PreviewProvider: Send + Sync {
    fn load_preview(&self, path: &Path) -> Result<PreviewContent, String>;
}

#[must_use]
pub fn parse_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[..8] != SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Some((w, h))
}

#[must_use]
pub fn parse_gif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 10 || (&bytes[..6] != b"GIF87a" && &bytes[..6] != b"GIF89a") {
        return None;
    }
    let w = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let h = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    Some((w, h))
}

#[must_use]
pub fn parse_webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 16 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    match &bytes[12..16] {
        b"VP8X" if bytes.len() >= 30 => {
            let w = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]) + 1;
            let h = u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]) + 1;
            Some((w, h))
        }
        b"VP8L" if bytes.len() >= 25 && bytes[20] == 0x2F => {
            let b0 = u32::from(bytes[21]);
            let b1 = u32::from(bytes[22]);
            let b2 = u32::from(bytes[23]);
            let b3 = u32::from(bytes[24]);
            let w = 1 + (((b1 & 0x3F) << 8) | b0);
            let h = 1 + (((b3 & 0x0F) << 10) | (b2 << 2) | ((b1 & 0xC0) >> 6));
            Some((w, h))
        }
        b"VP8 " if bytes.len() >= 30 && bytes[23..26] == [0x9D, 0x01, 0x2A] => {
            let w = u32::from(u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF);
            let h = u32::from(u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF);
            Some((w, h))
        }
        _ => None,
    }
}

#[must_use]
pub fn parse_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut i = 2;
    while i + 1 < bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = bytes[i + 1];
        i += 2;
        if marker == 0xFF {
            i -= 1;
            continue;
        }
        if matches!(marker, 0xD8 | 0xD9 | 0x01 | 0xD0..=0xD7) {
            continue;
        }
        if i + 2 > bytes.len() {
            return None;
        }
        let seg_len = usize::from(u16::from_be_bytes([bytes[i], bytes[i + 1]]));
        if seg_len < 2 || i + seg_len > bytes.len() {
            return None;
        }
        if matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        ) && seg_len >= 7
        {
            let h = u32::from(u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]));
            let w = u32::from(u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]));
            return Some((w, h));
        }
        i += seg_len;
    }
    None
}

#[must_use]
pub fn detect_image_info(bytes: &[u8]) -> Option<(u32, u32, &'static str)> {
    if let Some((w, h)) = parse_png_dimensions(bytes) {
        return Some((w, h, "PNG"));
    }
    if let Some((w, h)) = parse_gif_dimensions(bytes) {
        return Some((w, h, "GIF"));
    }
    if let Some((w, h)) = parse_webp_dimensions(bytes) {
        return Some((w, h, "WEBP"));
    }
    if let Some((w, h)) = parse_jpeg_dimensions(bytes) {
        return Some((w, h, "JPEG"));
    }
    None
}

#[derive(Debug, Default, Clone, Copy)]
pub struct OsPreviewProvider;

fn cloud_placeholder_preview(path: &Path, title: String, size_bytes: u64) -> PreviewContent {
    PreviewContent {
        path: path.to_path_buf(),
        title,
        size_bytes,
        mime_hint: "application/x-cloud-placeholder".to_string(),
        kind: PreviewKind::MetadataOnly,
    }
}

impl PreviewProvider for OsPreviewProvider {
    fn load_preview(&self, path: &Path) -> Result<PreviewContent, String> {
        let sym_meta = std::fs::symlink_metadata(path)
            .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
        let title = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());

        if is_cloud_placeholder_metadata(&sym_meta) {
            return Ok(cloud_placeholder_preview(path, title, sym_meta.len()));
        }

        let meta = if sym_meta.file_type().is_symlink() {
            std::fs::metadata(path).map_err(|e| format!("cannot stat {}: {e}", path.display()))?
        } else {
            sym_meta
        };
        let size_bytes = meta.len();

        if meta.is_dir() {
            return Ok(PreviewContent {
                path: path.to_path_buf(),
                title,
                size_bytes: 0,
                mime_hint: "inode/directory".to_string(),
                kind: PreviewKind::MetadataOnly,
            });
        }

        if is_cloud_placeholder_metadata(&meta) {
            return Ok(cloud_placeholder_preview(path, title, size_bytes));
        }

        if !meta.file_type().is_file() {
            return Ok(PreviewContent {
                path: path.to_path_buf(),
                title,
                size_bytes: 0,
                mime_hint: "inode/special".to_string(),
                kind: PreviewKind::MetadataOnly,
            });
        }

        let mut file = std::fs::File::open(path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        let mut buf = vec![0u8; MAX_TEXT_PREVIEW_BYTES];
        let mut filled = 0usize;
        while filled < buf.len() {
            match file.read(&mut buf[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
            }
        }
        buf.truncate(filled);

        if let Some((width, height, format)) = detect_image_info(&buf) {
            return Ok(PreviewContent {
                path: path.to_path_buf(),
                title,
                size_bytes,
                mime_hint: format!("image/{}", format.to_ascii_lowercase()),
                kind: PreviewKind::ImageInfo {
                    width,
                    height,
                    format: format.to_string(),
                },
            });
        }

        if !buf.contains(&0) {
            let valid_utf8 = match std::str::from_utf8(&buf) {
                Ok(text) => Some(text),
                Err(err) if err.error_len().is_none() => {
                    std::str::from_utf8(&buf[..err.valid_up_to()]).ok()
                }
                Err(_) => None,
            };
            if let Some(text) = valid_utf8 {
                return Ok(PreviewContent {
                    path: path.to_path_buf(),
                    title,
                    size_bytes,
                    mime_hint: "text/plain".to_string(),
                    kind: PreviewKind::TextSnippet(text.to_string()),
                });
            }
        }

        Ok(PreviewContent {
            path: path.to_path_buf(),
            title,
            size_bytes,
            mime_hint: "application/octet-stream".to_string(),
            kind: PreviewKind::MetadataOnly,
        })
    }
}

#[derive(Debug, Clone)]
pub struct MockPreviewProvider {
    result: Result<PreviewContent, String>,
}

impl MockPreviewProvider {
    #[must_use]
    pub fn with_content(content: PreviewContent) -> Self {
        Self {
            result: Ok(content),
        }
    }

    #[must_use]
    pub fn failing(error: impl Into<String>) -> Self {
        Self {
            result: Err(error.into()),
        }
    }
}

impl PreviewProvider for MockPreviewProvider {
    fn load_preview(&self, _path: &Path) -> Result<PreviewContent, String> {
        self.result.clone()
    }
}

pub trait MotionPreferencesProvider: Send + Sync {
    fn prefers_reduced_motion(&self) -> bool;

    fn is_on_battery(&self) -> bool;

    fn detect_preset(&self) -> MotionPreset {
        if self.prefers_reduced_motion() {
            MotionPreset::Reduced
        } else if self.is_on_battery() {
            MotionPreset::Eco
        } else {
            MotionPreset::FullMotion
        }
    }
}

#[must_use]
pub fn parse_gnome_enable_animations(output: &str) -> Option<bool> {
    match output.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

#[must_use]
pub fn parse_power_supply_online(contents: &str) -> Option<bool> {
    match contents.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct OsMotionPreferencesProvider;

impl MotionPreferencesProvider for OsMotionPreferencesProvider {
    fn prefers_reduced_motion(&self) -> bool {
        os_prefers_reduced_motion()
    }

    fn is_on_battery(&self) -> bool {
        os_is_on_battery()
    }
}

#[cfg(windows)]
fn os_prefers_reduced_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
    };
    let mut enabled: i32 = 1;
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast(),
            0,
        )
    };
    ok != 0 && enabled == 0
}

#[cfg(windows)]
fn os_is_on_battery() -> bool {
    #[repr(C)]
    struct SystemPowerStatus {
        ac_line_status: u8,
        battery_flag: u8,
        battery_life_percent: u8,
        system_status_flag: u8,
        battery_life_time: u32,
        battery_full_life_time: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemPowerStatus(lp_system_power_status: *mut SystemPowerStatus) -> i32;
    }

    let mut status = SystemPowerStatus {
        ac_line_status: 255,
        battery_flag: 0,
        battery_life_percent: 255,
        system_status_flag: 0,
        battery_life_time: u32::MAX,
        battery_full_life_time: u32::MAX,
    };
    let ok = unsafe { GetSystemPowerStatus(&mut status) };
    ok != 0 && status.ac_line_status == 0
}

#[cfg(not(windows))]
fn os_prefers_reduced_motion() -> bool {
    use std::process::Stdio;
    let Ok(mut child) = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "enable-animations"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if wait_child_with_timeout(&mut child, CHILD_WAIT_TIMEOUT).is_err() {
        return false;
    }
    let Some(mut stdout) = child.stdout.take() else {
        return false;
    };
    let mut text = String::new();
    let _ = stdout.read_to_string(&mut text);
    matches!(parse_gnome_enable_animations(&text), Some(false))
}

#[cfg(not(windows))]
fn os_is_on_battery() -> bool {
    let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else {
        return false;
    };
    let mut saw_ac = false;
    let mut any_online = false;
    for entry in entries.flatten() {
        let online_path = entry.path().join("online");
        if let Ok(contents) = std::fs::read_to_string(online_path) {
            saw_ac = true;
            if parse_power_supply_online(&contents) == Some(true) {
                any_online = true;
            }
        }
    }
    saw_ac && !any_online
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MockMotionPreferencesProvider {
    pub reduced_motion: bool,
    pub on_battery: bool,
}

impl MockMotionPreferencesProvider {
    #[must_use]
    pub const fn new(reduced_motion: bool, on_battery: bool) -> Self {
        Self {
            reduced_motion,
            on_battery,
        }
    }
}

impl MotionPreferencesProvider for MockMotionPreferencesProvider {
    fn prefers_reduced_motion(&self) -> bool {
        self.reduced_motion
    }

    fn is_on_battery(&self) -> bool {
        self.on_battery
    }
}


