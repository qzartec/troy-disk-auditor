//! OS integration: file manager reveal, lightweight file previews, and motion preferences.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use troy_model::MotionPreset;

use crate::safety::TargetOs;

/// Maximum bytes read from a file when building a text preview snippet (16 KiB).
pub const MAX_TEXT_PREVIEW_BYTES: usize = 16 * 1024;

/// Pure description of a shell command used to reveal a path in the OS file manager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileManagerCommandSpec {
    pub program: String,
    pub args: Vec<String>,
}

/// Percent-encodes a local filesystem path as a `file://` URI.
#[must_use]
pub fn percent_encode_file_uri(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from("file://");
    if !raw.starts_with('/') {
        out.push('/');
    }
    for byte in raw.bytes() {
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

/// Builds the OS-specific command to reveal `path` in the default file manager.
#[must_use]
pub fn build_reveal_command(path: &Path, os: TargetOs) -> FileManagerCommandSpec {
    match os {
        TargetOs::Windows => FileManagerCommandSpec {
            program: "explorer.exe".to_string(),
            args: vec![
                "/select,".to_string(),
                path.to_string_lossy().into_owned(),
            ],
        },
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

/// Bridge for revealing files or directories in the OS file manager.
pub trait FileManagerBridge: Send + Sync {
    /// Opens the OS file manager with `path` selected.
    ///
    /// # Errors
    ///
    /// Returns an error if the file manager cannot be launched.
    fn reveal_in_file_manager(&self, path: &Path) -> Result<(), String>;
}

/// Operating-system backed [`FileManagerBridge`].
#[derive(Debug, Default, Clone, Copy)]
pub struct OsFileManagerBridge;

impl FileManagerBridge for OsFileManagerBridge {
    fn reveal_in_file_manager(&self, path: &Path) -> Result<(), String> {
        let spec = build_reveal_command(path, TargetOs::current());
        Command::new(&spec.program)
            .args(&spec.args)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("failed to launch {}: {e}", spec.program))
    }
}

/// Deterministic in-memory [`FileManagerBridge`] for tests.
#[derive(Debug, Default)]
pub struct MockFileManagerBridge {
    revealed: Mutex<Vec<PathBuf>>,
    forced_error: Mutex<Option<String>>,
}

impl MockFileManagerBridge {
    /// Creates an empty mock bridge.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Configures subsequent calls to fail with `message`.
    pub fn set_error(&self, message: impl Into<String>) {
        if let Ok(mut err) = self.forced_error.lock() {
            *err = Some(message.into());
        }
    }

    /// Returns all paths successfully revealed.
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

/// Lightweight preview payload displayed in the Inspector / Quick Preview panel.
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

/// Full preview response returned by a [`PreviewProvider`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewContent {
    pub path: PathBuf,
    pub title: String,
    pub size_bytes: u64,
    pub mime_hint: String,
    pub kind: PreviewKind,
}

/// Provider generating lightweight previews without heavyweight decoders.
pub trait PreviewProvider: Send + Sync {
    /// Loads a preview for `path`.
    ///
    /// # Errors
    ///
    /// Returns an error if `path` cannot be inspected or read.
    fn load_preview(&self, path: &Path) -> Result<PreviewContent, String>;
}

/// Parses width and height from a PNG header.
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

/// Parses width and height from a GIF header.
#[must_use]
pub fn parse_gif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 10 || (&bytes[..6] != b"GIF87a" && &bytes[..6] != b"GIF89a") {
        return None;
    }
    let w = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let h = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    Some((w, h))
}

/// Parses width and height from a WEBP header (`VP8X`, `VP8L`, or `VP8 `).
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

/// Parses width and height from a JPEG header by scanning for SOF markers.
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
        if matches!(marker, 0xC0..=0xC3) && seg_len >= 7 {
            let h = u32::from(u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]));
            let w = u32::from(u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]));
            return Some((w, h));
        }
        i += seg_len;
    }
    None
}

/// Detects image format and dimensions from the leading bytes of a file.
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

/// Operating-system backed [`PreviewProvider`].
#[derive(Debug, Default, Clone, Copy)]
pub struct OsPreviewProvider;

impl PreviewProvider for OsPreviewProvider {
    fn load_preview(&self, path: &Path) -> Result<PreviewContent, String> {
        let meta = std::fs::metadata(path)
            .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
        let title = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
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
                // If we truncated right in the middle of a multi-byte UTF-8 code point
                // at the 16 KiB preview cap, keep the valid UTF-8 prefix.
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

/// Deterministic in-memory [`PreviewProvider`] for tests.
#[derive(Debug, Clone)]
pub struct MockPreviewProvider {
    result: Result<PreviewContent, String>,
}

impl MockPreviewProvider {
    /// Creates a mock preview provider returning `content`.
    #[must_use]
    pub fn with_content(content: PreviewContent) -> Self {
        Self {
            result: Ok(content),
        }
    }

    /// Creates a mock preview provider returning `error`.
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

/// Provider querying OS accessibility reduced-motion and battery power state.
pub trait MotionPreferencesProvider: Send + Sync {
    /// Returns `true` if the user has requested reduced animations in OS settings.
    fn prefers_reduced_motion(&self) -> bool;

    /// Returns `true` if the device is currently running on battery power.
    fn is_on_battery(&self) -> bool;

    /// Computes the recommended [`MotionPreset`] from accessibility and power state.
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

/// Parses `gsettings get org.gnome.desktop.interface enable-animations` output.
/// Returns `Some(true)` if animations are enabled, `Some(false)` if disabled.
#[must_use]
pub fn parse_gnome_enable_animations(output: &str) -> Option<bool> {
    match output.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Parses Linux `/sys/class/power_supply/*/online` contents.
/// Returns `Some(true)` when connected to AC power (`"1"`), `Some(false)` on battery (`"0"`).
#[must_use]
pub fn parse_power_supply_online(contents: &str) -> Option<bool> {
    match contents.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

/// Operating-system backed [`MotionPreferencesProvider`].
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
    // SAFETY: `enabled` is a valid out-parameter of size `BOOL` (i32).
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
    // SAFETY: `status` is properly initialized and aligned for `GetSystemPowerStatus`.
    let ok = unsafe { GetSystemPowerStatus(&mut status) };
    ok != 0 && status.ac_line_status == 0
}

#[cfg(not(windows))]
fn os_prefers_reduced_motion() -> bool {
    let Ok(out) = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "enable-animations"])
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&out.stdout);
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

/// Deterministic in-memory [`MotionPreferencesProvider`] for tests.
#[derive(Debug, Clone, Copy, Default)]
pub struct MockMotionPreferencesProvider {
    pub reduced_motion: bool,
    pub on_battery: bool,
}

impl MockMotionPreferencesProvider {
    /// Creates a mock provider with the specified flags.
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



