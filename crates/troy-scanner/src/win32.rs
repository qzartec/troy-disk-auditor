use std::hash::Hasher;
use std::path::Path;

use troy_model::path_norm::{classify_windows_path_bytes, WindowsPathKind};
use troy_model::DriveMediaType;

use crate::engine::FxHasher;

pub const ATTR_DIRECTORY: u32 = 0x0000_0010;
pub const ATTR_SPARSE_FILE: u32 = 0x0000_0200;
pub const ATTR_REPARSE_POINT: u32 = 0x0000_0400;
pub const ATTR_COMPRESSED: u32 = 0x0000_0800;
pub const ATTR_OFFLINE: u32 = 0x0000_1000;
pub const ATTR_RECALL_ON_OPEN: u32 = 0x0004_0000;
pub const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

pub const IO_REPARSE_TAG_NAME_SURROGATE_BIT: u32 = 0x2000_0000;
pub const REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
pub const REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

#[must_use]
pub fn to_extended_length_path(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    match classify_windows_path_bytes(&raw) {
        WindowsPathKind::ExtendedUnc { .. }
        | WindowsPathKind::ExtendedDrive { .. }
        | WindowsPathKind::ExtendedVolumeGuid { .. }
        | WindowsPathKind::BlockedDeviceNamespace { .. }
        | WindowsPathKind::MalformedExtendedEmpty => raw,
        WindowsPathKind::StandardUnc {
            server_and_share_tail,
        } => format!("\\\\?\\UNC\\{server_and_share_tail}"),
        WindowsPathKind::StandardLocalOrRelative { .. } => format!("\\\\?\\{raw}"),
    }
}

#[must_use]
pub const fn is_cloud_only_attributes(attrs: u32) -> bool {
    (attrs & (ATTR_OFFLINE | ATTR_RECALL_ON_DATA_ACCESS | ATTR_RECALL_ON_OPEN)) != 0
}

#[must_use]
pub const fn is_reparse_attributes(attrs: u32) -> bool {
    (attrs & ATTR_REPARSE_POINT) != 0
}

#[must_use]
pub const fn is_name_surrogate_reparse_tag(tag: u32) -> bool {
    tag == 0 || (tag & IO_REPARSE_TAG_NAME_SURROGATE_BIT) != 0
}

#[must_use]
pub const fn is_compressed_or_sparse(attrs: u32) -> bool {
    (attrs & (ATTR_COMPRESSED | ATTR_SPARSE_FILE)) != 0
}

#[must_use]
pub const fn is_symlink_reparse_tag(tag: u32) -> bool {
    tag == REPARSE_TAG_SYMLINK
}

#[must_use]
pub const fn is_mount_point_reparse_tag(tag: u32) -> bool {
    tag == REPARSE_TAG_MOUNT_POINT
}

#[must_use]
pub const fn is_cloud_reparse_tag(tag: u32) -> bool {
    (tag & 0xFFFF_0FFF) == 0x9000_001A
}

#[must_use]
pub const fn file_size_from_parts(high: u32, low: u32) -> u64 {
    ((high as u64) << 32) | (low as u64)
}

#[must_use]
pub const fn file_index_from_parts(high: u32, low: u32) -> u128 {
    ((high as u128) << 32) | (low as u128)
}

#[must_use]
pub const fn round_up_to_cluster(size: u64, cluster_size: u64) -> u64 {
    if size == 0 || cluster_size <= 1 {
        return size;
    }
    let rem = size % cluster_size;
    if rem == 0 {
        size
    } else {
        size.saturating_add(cluster_size - rem)
    }
}

#[must_use]
pub fn extract_volume_root(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    match classify_windows_path_bytes(&raw) {
        WindowsPathKind::ExtendedUnc {
            server_and_share_tail,
        }
        | WindowsPathKind::StandardUnc {
            server_and_share_tail,
        } => {
            let mut parts = server_and_share_tail.split('\\').filter(|s| !s.is_empty());
            if let (Some(server), Some(share)) = (parts.next(), parts.next()) {
                return format!("\\\\{server}\\{share}\\");
            }
            raw
        }
        WindowsPathKind::ExtendedDrive { drive_letter, .. } => {
            format!("{}:\\", (drive_letter as char).to_ascii_uppercase())
        }
        WindowsPathKind::ExtendedVolumeGuid { guid_and_tail } => {
            if let Some(end) = guid_and_tail.find('}') {
                return format!("\\\\?\\{}\\", &guid_and_tail[..=end]);
            }
            raw
        }
        _ => {
            let bytes = raw.as_bytes();
            if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                return format!("{}:\\", (bytes[0] as char).to_ascii_uppercase());
            }
            raw
        }
    }
}

#[must_use]
pub fn extract_volume_device_path(path: &Path) -> Option<String> {
    let root = extract_volume_root(path);
    if let Some(rest) = root.strip_prefix("\\\\?\\") {
        let trimmed = rest.trim_end_matches('\\');
        if trimmed.len() >= 8 && trimmed.as_bytes()[..7].eq_ignore_ascii_case(b"volume{") {
            return Some(format!("\\\\.\\{trimmed}"));
        }
    }
    let bytes = root.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some(format!("\\\\.\\{}:", (bytes[0] as char).to_ascii_uppercase()))
    } else {
        None
    }
}

#[must_use]
pub const fn seek_penalty_to_media_type(incurs_seek_penalty: bool) -> DriveMediaType {
    if incurs_seek_penalty {
        DriveMediaType::Hdd
    } else {
        DriveMediaType::Ssd
    }
}

#[must_use]
pub fn format_physical_disk_id(disk_number: u32) -> String {
    format!("PhysicalDrive{disk_number}")
}

#[must_use]
pub fn format_physical_disk_ids(disk_numbers: &[u32]) -> Option<String> {
    if disk_numbers.is_empty() {
        return None;
    }
    let mut unique: Vec<u32> = disk_numbers.to_vec();
    unique.sort_unstable();
    unique.dedup();
    Some(
        unique
            .into_iter()
            .map(format_physical_disk_id)
            .collect::<Vec<_>>()
            .join("+"),
    )
}

#[must_use]
pub fn synthetic_smb_dev_id(share_root: &str) -> u64 {
    let mut hasher = FxHasher::default();
    for b in share_root.bytes() {
        hasher.write(&[b.to_ascii_lowercase()]);
    }
    hasher.finish() | 1
}

#[must_use]
pub fn is_unc_path(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    matches!(
        classify_windows_path_bytes(&raw),
        WindowsPathKind::ExtendedUnc { .. } | WindowsPathKind::StandardUnc { .. }
    )
}

#[must_use]
pub const fn is_transient_win32_network_error(code: u32) -> bool {
    matches!(code, 54 | 56 | 59 | 64 | 71 | 121 | 170 | 1237)
}

#[must_use]
pub const fn is_transient_local_lock_error(code: u32) -> bool {
    matches!(code, 32 | 33)
}

#[must_use]
pub const fn is_device_disconnect_win32(code: u32) -> bool {
    matches!(code, 21 | 55 | 433 | 1005 | 1006 | 1167)
}

#[must_use]
pub const fn is_transient_nt_network_status(status: i32) -> bool {
    matches!(
        status as u32,
        0xC000_009A | 0xC000_00B5 | 0xC000_00BF | 0xC000_00C4 | 0xC000_020C | 0xC000_020D
    )
}

#[must_use]
pub const fn is_device_disconnect_ntstatus(status: i32) -> bool {
    matches!(
        status as u32,
        0xC000_0013 | 0xC000_009D | 0xC000_00C0 | 0xC000_026E | 0xC000_02B6
    )
}

pub const NT_QUERY_LOCAL_BUF_BYTES: usize = 64 * 1024;
pub const NT_QUERY_NETWORK_BUF_BYTES: usize = 256 * 1024;
pub const NT_QUERY_MAX_BUF_BYTES: usize = 1024 * 1024;

#[must_use]
pub const fn nt_query_buffer_bytes(is_network: bool) -> usize {
    if is_network {
        NT_QUERY_NETWORK_BUF_BYTES
    } else {
        NT_QUERY_LOCAL_BUF_BYTES
    }
}

#[must_use]
pub fn is_dot_entry(name: &str) -> bool {
    name == "." || name == ".."
}

#[must_use]
pub const fn resolve_nt_allocated_bytes(
    attrs: u32,
    zero_alloc: bool,
    logical: u64,
    alloc_raw: u64,
) -> u64 {
    if zero_alloc {
        0
    } else if alloc_raw > 0 {
        alloc_raw
    } else if is_compressed_or_sparse(attrs) {
        0
    } else {
        logical
    }
}

#[must_use]
pub const fn compute_volume_stats_consistent(
    free_avail: u64,
    total_quota: u64,
    total_free: u64,
    physical_total_opt: Option<(u64, u64)>,
) -> (u64, u64, u64) {
    if free_avail == total_free {
        return (total_quota, total_free, total_quota.saturating_sub(total_free));
    }
    if let Some((phys_total, phys_free)) = physical_total_opt {
        if phys_total >= phys_free && phys_total > 0 {
            return (phys_total, phys_free, phys_total.saturating_sub(phys_free));
        }
    }
    (total_quota, free_avail, total_quota.saturating_sub(free_avail))
}

#[cfg(windows)]
mod imp {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;

    use troy_model::{DriveMediaType, RawOsName};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES,
        ERROR_PATH_NOT_FOUND, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW,
        FindNextFileW, GetCompressedFileSizeW, GetDiskFreeSpaceExW, GetDiskFreeSpaceW,
        GetDriveTypeW, GetFileAttributesW, GetFileInformationByHandle, GetFullPathNameW,
        GetVolumeInformationW, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FIND_FIRST_EX_LARGE_FETCH, INVALID_FILE_ATTRIBUTES, INVALID_FILE_SIZE, OPEN_EXISTING,
        WIN32_FIND_DATAW,
    };
    use windows_sys::Win32::System::Ioctl::{
        PropertyStandardQuery, StorageDeviceSeekPenaltyProperty, DEVICE_SEEK_PENALTY_DESCRIPTOR,
        IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_PROPERTY_QUERY, VOLUME_DISK_EXTENTS,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    use super::{
        compute_volume_stats_consistent, extract_volume_device_path, extract_volume_root,
        file_index_from_parts, file_size_from_parts, format_physical_disk_ids,
        is_cloud_only_attributes, is_compressed_or_sparse, is_device_disconnect_ntstatus,
        is_device_disconnect_win32, is_name_surrogate_reparse_tag, is_reparse_attributes,
        is_symlink_reparse_tag, is_transient_local_lock_error, is_transient_nt_network_status,
        is_transient_win32_network_error, is_unc_path, nt_query_buffer_bytes,
        resolve_nt_allocated_bytes, seek_penalty_to_media_type, synthetic_smb_dev_id,
        NT_QUERY_LOCAL_BUF_BYTES, NT_QUERY_MAX_BUF_BYTES, NT_QUERY_NETWORK_BUF_BYTES,
    };
    use crate::engine::CancellationToken;
    use crate::traits::{
        CompactDirEntry, DeviceProbe, DirEntryMeta, DirListingBatch, DirReadOptions, FileIdentity,
        FsBackend, MetadataOrder, ScanError, VolumeStats,
    };

    const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;

    const FILE_LIST_DIRECTORY: u32 = 0x0000_0001;
    const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
    const SYNCHRONIZE: u32 = 0x0010_0000;

    const STATUS_SUCCESS: i32 = 0;
    const STATUS_BUFFER_OVERFLOW: i32 = -2_147_483_643;
    const STATUS_NO_MORE_FILES: i32 = -2_147_483_642;
    const STATUS_NOT_IMPLEMENTED: i32 = -1_073_741_822;
    const STATUS_INVALID_INFO_CLASS: i32 = -1_073_741_821;
    const STATUS_INFO_LENGTH_MISMATCH: i32 = -1_073_741_820;
    const STATUS_INVALID_PARAMETER: i32 = -1_073_741_811;
    const STATUS_NO_SUCH_FILE: i32 = -1_073_741_809;
    const STATUS_INVALID_DEVICE_REQUEST: i32 = -1_073_741_808;
    const STATUS_ACCESS_DENIED: i32 = -1_073_741_790;
    const STATUS_NOT_SUPPORTED: i32 = -1_073_741_637;

    const FILE_ID_FULL_DIR_INFO_CLASS: u32 = 38;
    const FILE_ID_EXTD_DIR_INFO_CLASS: u32 = 60;

    const DIR_STRATEGY_EXTD: u8 = 0;
    const DIR_STRATEGY_FULL: u8 = 1;
    const DIR_STRATEGY_FIND_FIRST: u8 = 2;

    const DRIVE_REMOTE: u32 = 4;
    const RETRY_DELAYS_MS: [u64; 4] = [0, 75, 225, 600];
    const COOPERATIVE_SLEEP_SLICE_MS: u64 = 25;

    struct OwnedWinHandle(HANDLE);

    impl OwnedWinHandle {
        fn new(raw: HANDLE) -> Option<Self> {
            if raw == INVALID_HANDLE_VALUE || raw.is_null() {
                None
            } else {
                Some(Self(raw))
            }
        }

        #[inline]
        fn raw(&self) -> HANDLE {
            self.0
        }
    }

    impl Drop for OwnedWinHandle {
        fn drop(&mut self) {
            if self.0 != INVALID_HANDLE_VALUE && !self.0.is_null() {
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    struct OwnedFindHandle(HANDLE);

    impl OwnedFindHandle {
        fn new(raw: HANDLE) -> Option<Self> {
            if raw == INVALID_HANDLE_VALUE || raw.is_null() {
                None
            } else {
                Some(Self(raw))
            }
        }

        #[inline]
        fn raw(&self) -> HANDLE {
            self.0
        }
    }

    impl Drop for OwnedFindHandle {
        fn drop(&mut self) {
            if self.0 != INVALID_HANDLE_VALUE && !self.0.is_null() {
                unsafe { FindClose(self.0) };
            }
        }
    }

    struct WidePrefixGuard<'a> {
        buf: &'a mut Vec<u16>,
        base_len: usize,
    }

    impl<'a> WidePrefixGuard<'a> {
        fn new(buf: &'a mut Vec<u16>) -> Self {
            let base_len = buf.len();
            Self { buf, base_len }
        }
    }

    impl Drop for WidePrefixGuard<'_> {
        fn drop(&mut self) {
            self.buf.truncate(self.base_len);
        }
    }

    fn cooperative_sleep_ms(
        base_ms: u64,
        attempt: usize,
        cancel: Option<&CancellationToken>,
    ) -> Result<(), ScanError> {
        if cancel.is_some_and(CancellationToken::is_stopping) {
            return Err(ScanError::Cancelled);
        }
        if base_ms == 0 {
            std::thread::yield_now();
            return Ok(());
        }
        let jitter = ((attempt as u64).wrapping_mul(37) % 29) + 1;
        let mut remaining = base_ms.saturating_add(jitter);
        while remaining > 0 {
            if cancel.is_some_and(CancellationToken::is_stopping) {
                return Err(ScanError::Cancelled);
            }
            let slice = remaining.min(COOPERATIVE_SLEEP_SLICE_MS);
            std::thread::sleep(Duration::from_millis(slice));
            remaining = remaining.saturating_sub(slice);
        }
        if cancel.is_some_and(CancellationToken::is_stopping) {
            return Err(ScanError::Cancelled);
        }
        Ok(())
    }

    fn share_strategy_cache() -> &'static Mutex<HashMap<String, u8>> {
        static CACHE: OnceLock<Mutex<HashMap<String, u8>>> = OnceLock::new();
        CACHE.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn get_cached_strategy(share_root: &str) -> u8 {
        share_strategy_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(share_root)
            .copied()
            .unwrap_or(DIR_STRATEGY_EXTD)
    }

    fn set_cached_strategy(share_root: String, strategy: u8) {
        let mut cache = share_strategy_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if cache.len() >= 128 && !cache.contains_key(&share_root) {
            cache.clear();
        }
        cache.insert(share_root, strategy);
    }

    fn is_remote_drive_path(path: &Path) -> bool {
        let root = extract_volume_root(path);
        let bytes = root.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            let wide = to_wide_null(&root);
            return unsafe { GetDriveTypeW(wide.as_ptr()) } == DRIVE_REMOTE;
        }
        false
    }

    const NT_QUERY_BUF_U64_LEN: usize = NT_QUERY_NETWORK_BUF_BYTES / 8;
    const NT_QUERY_MAX_U64_LEN: usize = NT_QUERY_MAX_BUF_BYTES / 8;
    const CHUNK_ENTRIES: usize = 512;
    type ChunkSink<'a> = dyn FnMut(DirListingBatch) -> Result<(), ScanError> + 'a;

    #[repr(C)]
    struct IoStatusBlock {
        status_or_pointer: usize,
        information: usize,
    }

    #[repr(C)]
    struct FileIdFullDirInfoHeader {
        next_entry_offset: u32,
        file_index: u32,
        creation_time: i64,
        last_access_time: i64,
        last_write_time: i64,
        change_time: i64,
        end_of_file: i64,
        allocation_size: i64,
        file_attributes: u32,
        file_name_length: u32,
        ea_size: u32,
        _pad: u32,
        file_id: i64,
    }

    #[repr(C)]
    struct FileIdExtdDirInfoHeader {
        next_entry_offset: u32,
        file_index: u32,
        creation_time: i64,
        last_access_time: i64,
        last_write_time: i64,
        change_time: i64,
        end_of_file: i64,
        allocation_size: i64,
        file_attributes: u32,
        file_name_length: u32,
        ea_size: u32,
        reparse_point_tag: u32,
        file_id: [u8; 16],
    }

    const _: () = {
        assert!(std::mem::size_of::<FileIdFullDirInfoHeader>() == 80);
        assert!(std::mem::size_of::<FileIdExtdDirInfoHeader>() == 88);
    };

    #[link(name = "ntdll")]
    extern "system" {
        fn NtQueryDirectoryFile(
            file_handle: HANDLE,
            event: HANDLE,
            apc_routine: *const core::ffi::c_void,
            apc_context: *const core::ffi::c_void,
            io_status_block: *mut IoStatusBlock,
            file_information: *mut core::ffi::c_void,
            length: u32,
            file_information_class: u32,
            return_single_entry: u8,
            file_name: *const core::ffi::c_void,
            restart_scan: u8,
        ) -> i32;
    }

    thread_local! {
        static NT_QUERY_BUF: RefCell<Vec<u64>> = RefCell::new(vec![0u64; NT_QUERY_BUF_U64_LEN]);
        static WIDE_PATH_BUF: RefCell<Vec<u16>> = RefCell::new(Vec::with_capacity(512));
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    fn resolve_volume_mount_point_wide(path: &Path) -> Option<Vec<u16>> {
        let mut wide = Vec::with_capacity(264);
        encode_extended_wide(path, &mut wide);
        let mut vol_path = vec![0u16; wide.len().max(265) + 1];
        let ok = unsafe {
            GetVolumePathNameW(wide.as_ptr(), vol_path.as_mut_ptr(), vol_path.len() as u32)
        };
        if ok == 0 {
            return None;
        }
        let nul_pos = vol_path.iter().position(|&c| c == 0).unwrap_or(vol_path.len());
        vol_path.truncate(nul_pos + 1);
        Some(vol_path)
    }

    fn resolve_volume_guid_path(path: &Path) -> Option<String> {
        let vol_path = resolve_volume_mount_point_wide(path)?;
        let mut guid_buf = [0u16; 64];
        let ok = unsafe {
            GetVolumeNameForVolumeMountPointW(
                vol_path.as_ptr(),
                guid_buf.as_mut_ptr(),
                guid_buf.len() as u32,
            )
        };
        if ok == 0 {
            return None;
        }
        let len = guid_buf.iter().position(|&c| c == 0).unwrap_or(guid_buf.len());
        if len == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&guid_buf[..len]))
    }

    fn is_ntfs(path: &Path) -> bool {
        let Some(root) = resolve_volume_mount_point_wide(path) else {
            return false;
        };
        let mut name = [0u16; 32];
        let ok = unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                name.as_mut_ptr(),
                name.len() as u32,
            ) != 0
        };
        ok && name.starts_with(&b"NTFS\0".map(u16::from))
    }

    #[inline]
    fn is_dot_entry_utf16(utf16: &[u16]) -> bool {
        matches!(utf16, [0x002E] | [0x002E, 0x002E])
    }

    #[inline]
    fn push_utf16_name(buf: &mut String, utf16: &[u16]) -> Result<(u32, u16, bool), ScanError> {
        let start = buf.len();
        let start_u32 = u32::try_from(start).map_err(|_| ScanError::CapacityExceeded)?;
        let mut had_invalid_surrogate = false;
        if utf16.iter().all(|&c| c < 0x80) {
            buf.reserve(utf16.len());
            let bytes = unsafe { buf.as_mut_vec() };
            for &c in utf16 {
                bytes.push(c as u8);
            }
        } else {
            for ch in std::char::decode_utf16(utf16.iter().copied()) {
                match ch {
                    Ok(c) => buf.push(c),
                    Err(_) => {
                        had_invalid_surrogate = true;
                        buf.push(char::REPLACEMENT_CHARACTER);
                    }
                }
            }
        }
        let mut len = buf.len() - start;
        if len > u16::MAX as usize {
            len = u16::MAX as usize;
            while len > 0 && !buf.is_char_boundary(start + len) {
                len -= 1;
            }
            buf.truncate(start + len);
        }
        if u32::try_from(start + len).is_err() {
            buf.truncate(start);
            return Err(ScanError::CapacityExceeded);
        }
        Ok((start_u32, len as u16, had_invalid_surrogate))
    }

    fn encode_extended_wide(path: &Path, buf: &mut Vec<u16>) {
        buf.clear();
        let norm = |c: u16| if c == b'/' as u16 { b'\\' as u16 } else { c };
        let mut raw_wide: Vec<u16> = path.as_os_str().encode_wide().map(norm).collect();
        if raw_wide.is_empty() {
            buf.push(0);
            return;
        }

        let starts_ext = raw_wide.len() >= 4
            && raw_wide[0] == b'\\' as u16
            && raw_wide[1] == b'\\' as u16
            && raw_wide[2] == b'?' as u16
            && raw_wide[3] == b'\\' as u16;

        let starts_device = raw_wide.len() >= 4
            && raw_wide[0] == b'\\' as u16
            && raw_wide[1] == b'\\' as u16
            && raw_wide[2] == b'.' as u16
            && raw_wide[3] == b'\\' as u16;

        let starts_unc = !starts_ext
            && !starts_device
            && raw_wide.len() >= 2
            && raw_wide[0] == b'\\' as u16
            && raw_wide[1] == b'\\' as u16;

        let starts_drive = !starts_ext
            && !starts_device
            && !starts_unc
            && raw_wide.len() >= 2
            && raw_wide[0] <= 0x7F
            && (raw_wide[0] as u8).is_ascii_alphabetic()
            && raw_wide[1] == b':' as u16;

        if !starts_ext && !starts_device && !starts_unc && !starts_drive {
            raw_wide.push(0);
            let mut full = vec![0u16; 32768];
            let written = unsafe {
                GetFullPathNameW(
                    raw_wide.as_ptr(),
                    full.len() as u32,
                    full.as_mut_ptr(),
                    ptr::null_mut(),
                )
            } as usize;
            if written > 0 && written < full.len() {
                raw_wide.clear();
                raw_wide.extend_from_slice(&full[..written]);
            } else {
                raw_wide.pop();
            }
        }

        let starts_ext = raw_wide.len() >= 4
            && raw_wide[0] == b'\\' as u16
            && raw_wide[1] == b'\\' as u16
            && raw_wide[2] == b'?' as u16
            && raw_wide[3] == b'\\' as u16;
        let starts_device = raw_wide.len() >= 4
            && raw_wide[0] == b'\\' as u16
            && raw_wide[1] == b'\\' as u16
            && raw_wide[2] == b'.' as u16
            && raw_wide[3] == b'\\' as u16;
        let starts_unc = !starts_ext
            && !starts_device
            && raw_wide.len() >= 2
            && raw_wide[0] == b'\\' as u16
            && raw_wide[1] == b'\\' as u16;
        let starts_drive = !starts_ext
            && !starts_device
            && !starts_unc
            && raw_wide.len() >= 2
            && raw_wide[0] <= 0x7F
            && (raw_wide[0] as u8).is_ascii_alphabetic()
            && raw_wide[1] == b':' as u16;

        if starts_unc {
            for &b in b"\\\\?\\UNC\\" {
                buf.push(u16::from(b));
            }
            buf.extend_from_slice(&raw_wide[2..]);
        } else {
            if starts_drive {
                for &b in b"\\\\?\\" {
                    buf.push(u16::from(b));
                }
            }
            buf.extend_from_slice(&raw_wide);
        }

        if buf.last() == Some(&(b':' as u16)) {
            buf.push(b'\\' as u16);
        }
        buf.push(0);
    }

    fn map_win32_error(path: &Path, code: u32) -> ScanError {
        if code == ERROR_ACCESS_DENIED {
            ScanError::AccessDenied {
                path: path.to_path_buf(),
            }
        } else if code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND {
            ScanError::NotFound {
                path: path.to_path_buf(),
            }
        } else if is_device_disconnect_win32(code) {
            ScanError::DeviceDisconnected {
                path: path.to_path_buf(),
                message: format!("win32 device disconnect error {code}"),
            }
        } else {
            ScanError::Io {
                path: path.to_path_buf(),
                message: format!("win32 error {code}"),
            }
        }
    }

    fn query_handle_info(
        path: &Path,
        is_dir: bool,
        follow_reparse: bool,
    ) -> Option<(FileIdentity, u32)> {
        let mut wide = Vec::with_capacity(260);
        encode_extended_wide(path, &mut wide);
        let mut flags = if is_dir {
            FILE_FLAG_BACKUP_SEMANTICS
        } else {
            0
        };
        if !follow_reparse {
            flags |= FILE_FLAG_OPEN_REPARSE_POINT;
        }
        let handle = OwnedWinHandle::new(unsafe {
            CreateFileW(
                wide.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                ptr::null(),
                OPEN_EXISTING,
                flags,
                ptr::null_mut(),
            )
        })?;
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetFileInformationByHandle(handle.raw(), &mut info) };
        if ok == 0 {
            return None;
        }
        let dev = u64::from(info.dwVolumeSerialNumber);
        let ino = file_index_from_parts(info.nFileIndexHigh, info.nFileIndexLow);
        if ino == 0 {
            return None;
        }
        Some((FileIdentity::new(dev, ino), info.nNumberOfLinks))
    }

    fn query_compressed_size_in_dir(
        dir_wide: &mut Vec<u16>,
        name_utf16: &[u16],
        fallback: u64,
    ) -> u64 {
        let guard = WidePrefixGuard::new(dir_wide);
        guard.buf.extend_from_slice(name_utf16);
        guard.buf.push(0);
        let mut high = 0u32;
        let low = unsafe { GetCompressedFileSizeW(guard.buf.as_ptr(), &mut high) };
        if low == INVALID_FILE_SIZE {
            let err = unsafe { windows_sys::Win32::Foundation::GetLastError() };
            if err != 0 {
                return fallback;
            }
        }
        file_size_from_parts(high, low)
    }

    enum NtQueryOutcome {
        Done(DirListingBatch),
        UnsupportedClass { poison_cache: bool },
        BufferTooSmall,
        TransientNetwork(i32),
    }

    fn read_utf16_unaligned(
        base_ptr: *const u8,
        name_start: usize,
        name_u16_len: usize,
        scratch: &mut Vec<u16>,
    ) {
        scratch.clear();
        scratch.resize(name_u16_len, 0u16);
        unsafe {
            ptr::copy_nonoverlapping(
                base_ptr.add(name_start),
                scratch.as_mut_ptr().cast::<u8>(),
                name_u16_len * 2,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_nt_entry(
        batch: &mut DirListingBatch,
        name_utf16: &[u16],
        attrs: u32,
        reparse_tag: u32,
        end_of_file: i64,
        allocation_size: i64,
        ino: u128,
        vol_serial: Option<u64>,
    ) -> Result<(), ScanError> {
        if is_dot_entry_utf16(name_utf16) {
            return Ok(());
        }
        let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;
        let is_reparse = is_reparse_attributes(attrs);
        let eff_tag = if is_reparse { reparse_tag } else { 0 };
        let is_surrogate_reparse = is_reparse && is_name_surrogate_reparse_tag(eff_tag);
        let is_symlink = is_surrogate_reparse && is_symlink_reparse_tag(eff_tag);
        let is_cloud = is_cloud_only_attributes(attrs);
        let logical = if is_dir { 0 } else { end_of_file.max(0) as u64 };
        let alloc_raw = allocation_size.max(0) as u64;
        let allocated = resolve_nt_allocated_bytes(
            attrs,
            is_dir || is_symlink || is_cloud,
            logical,
            alloc_raw,
        );
        let (file_id, nlink) = if !is_symlink && !is_cloud && ino != 0 {
            (
                vol_serial.map(|dev| FileIdentity::new(dev, ino)),
                u32::from(is_dir),
            )
        } else {
            (None, 1)
        };
        let entry_idx = batch.entries.len() as u32;
        let (name_offset, name_len, invalid_surrogate) =
            push_utf16_name(&mut batch.names, name_utf16)?;
        if invalid_surrogate {
            batch.record_raw_os_name(entry_idx, RawOsName::WindowsWide(name_utf16.to_vec()));
        }
        batch.entries.push(CompactDirEntry {
            name_offset,
            name_len,
            is_dir,
            is_symlink,
            is_reparse_point: is_surrogate_reparse,
            is_cloud_only: is_cloud,
            is_special: false,
            io_error: false,
            access_denied: false,
            allocated_bytes: allocated,
            logical_bytes: logical,
            file_id,
            dev_id: vol_serial,
            nlink,
        });
        Ok(())
    }

    enum NtStatusAction {
        Done,
        Continue,
        Outcome(NtQueryOutcome),
        Error(ScanError),
    }

    fn classify_nt_query_status(
        status: i32,
        information: usize,
        buf_bytes: usize,
        emitted: bool,
        is_network: bool,
        path: &Path,
    ) -> NtStatusAction {
        if status == STATUS_NO_MORE_FILES || status == STATUS_NO_SUCH_FILE {
            return NtStatusAction::Done;
        }
        if is_device_disconnect_ntstatus(status) {
            return NtStatusAction::Error(ScanError::DeviceDisconnected {
                path: path.to_path_buf(),
                message: format!("NTSTATUS 0x{:08X}", status as u32),
            });
        }
        if status == STATUS_BUFFER_OVERFLOW || status == STATUS_INFO_LENGTH_MISMATCH {
            if !emitted && buf_bytes < NT_QUERY_MAX_BUF_BYTES {
                return NtStatusAction::Outcome(NtQueryOutcome::BufferTooSmall);
            }
            if information == 0 {
                if !emitted {
                    return NtStatusAction::Outcome(NtQueryOutcome::UnsupportedClass {
                        poison_cache: false,
                    });
                }
                return NtStatusAction::Error(ScanError::Io {
                    path: path.to_path_buf(),
                    message: format!("directory enumeration overflow: {status:#X}"),
                });
            }
        }
        if status == STATUS_NOT_IMPLEMENTED
            || status == STATUS_INVALID_INFO_CLASS
            || status == STATUS_NOT_SUPPORTED
            || status == STATUS_INVALID_DEVICE_REQUEST
        {
            if !emitted {
                return NtStatusAction::Outcome(NtQueryOutcome::UnsupportedClass {
                    poison_cache: true,
                });
            }
            return NtStatusAction::Error(ScanError::Io {
                path: path.to_path_buf(),
                message: format!("directory enumeration interrupted: {status:#X}"),
            });
        }
        if status == STATUS_INVALID_PARAMETER {
            if !emitted {
                return NtStatusAction::Outcome(NtQueryOutcome::UnsupportedClass {
                    poison_cache: false,
                });
            }
            return NtStatusAction::Error(ScanError::Io {
                path: path.to_path_buf(),
                message: format!("directory enumeration invalid parameter: {status:#X}"),
            });
        }
        if status == STATUS_ACCESS_DENIED {
            return NtStatusAction::Error(ScanError::AccessDenied {
                path: path.to_path_buf(),
            });
        }
        if !emitted && is_network && is_transient_nt_network_status(status) {
            return NtStatusAction::Outcome(NtQueryOutcome::TransientNetwork(status));
        }
        if (status != STATUS_SUCCESS && status != STATUS_BUFFER_OVERFLOW) || information == 0 {
            return NtStatusAction::Error(ScanError::Io {
                path: path.to_path_buf(),
                message: format!(
                    "NtQueryDirectoryFile failed with NTSTATUS 0x{:08X}",
                    status as u32
                ),
            });
        }
        NtStatusAction::Continue
    }

    #[allow(clippy::too_many_arguments)]
    fn read_dir_nt_with_class(
        dir_handle: &OwnedWinHandle,
        vol_serial: Option<u64>,
        info_class: u32,
        is_network: bool,
        path: &Path,
        query_buf: &mut [u64],
        on_chunk: &mut Option<&mut ChunkSink<'_>>,
    ) -> Result<NtQueryOutcome, ScanError> {
        let mut batch = DirListingBatch::new();
        let mut emitted = false;
        let buf_bytes = std::mem::size_of_val(query_buf) as u32;
        let mut restart = 1u8;
        let mut unaligned_name_scratch: Vec<u16> = Vec::new();

        loop {
            let mut iosb = IoStatusBlock {
                status_or_pointer: 0,
                information: 0,
            };
            let status = unsafe {
                NtQueryDirectoryFile(
                    dir_handle.raw(),
                    ptr::null_mut(),
                    ptr::null(),
                    ptr::null(),
                    &mut iosb,
                    query_buf.as_mut_ptr().cast(),
                    buf_bytes,
                    info_class,
                    0,
                    ptr::null(),
                    restart,
                )
            };
            restart = 0;

            match classify_nt_query_status(
                status,
                iosb.information,
                buf_bytes as usize,
                emitted,
                is_network,
                path,
            ) {
                NtStatusAction::Done => break,
                NtStatusAction::Outcome(out) => return Ok(out),
                NtStatusAction::Error(err) => return Err(err),
                NtStatusAction::Continue => {}
            }

            let filled_bytes = iosb.information.min(buf_bytes as usize);
            let base_ptr = query_buf.as_ptr().cast::<u8>();
            let mut offset = 0usize;

            loop {
                let (hdr_size, next_entry_offset, name_bytes, attrs, reparse_tag, eof, alloc, ino) =
                    if info_class == FILE_ID_EXTD_DIR_INFO_CLASS {
                        let hs = std::mem::size_of::<FileIdExtdDirInfoHeader>();
                        if offset.checked_add(hs).is_none_or(|end| end > filled_bytes) {
                            break;
                        }
                        let hdr = unsafe {
                            ptr::read_unaligned(
                                base_ptr.add(offset).cast::<FileIdExtdDirInfoHeader>(),
                            )
                        };
                        (
                            hs,
                            hdr.next_entry_offset,
                            hdr.file_name_length as usize,
                            hdr.file_attributes,
                            hdr.reparse_point_tag,
                            hdr.end_of_file,
                            hdr.allocation_size,
                            u128::from_le_bytes(hdr.file_id),
                        )
                    } else {
                        let hs = std::mem::size_of::<FileIdFullDirInfoHeader>();
                        if offset.checked_add(hs).is_none_or(|end| end > filled_bytes) {
                            break;
                        }
                        let hdr = unsafe {
                            ptr::read_unaligned(
                                base_ptr.add(offset).cast::<FileIdFullDirInfoHeader>(),
                            )
                        };
                        (
                            hs,
                            hdr.next_entry_offset,
                            hdr.file_name_length as usize,
                            hdr.file_attributes,
                            hdr.ea_size,
                            hdr.end_of_file,
                            hdr.allocation_size,
                            (hdr.file_id as u64) as u128,
                        )
                    };

                let name_start = offset + hdr_size;
                if name_bytes >= 2
                    && name_start
                        .checked_add(name_bytes)
                        .is_some_and(|end| end <= filled_bytes)
                {
                    let name_u16_len = name_bytes / 2;
                    let name_utf16: &[u16] = if (name_start & 1) == 0 {
                        let name_ptr = unsafe { base_ptr.add(name_start).cast::<u16>() };
                        unsafe { std::slice::from_raw_parts(name_ptr, name_u16_len) }
                    } else {
                        read_utf16_unaligned(
                            base_ptr,
                            name_start,
                            name_u16_len,
                            &mut unaligned_name_scratch,
                        );
                        &unaligned_name_scratch
                    };
                    push_nt_entry(
                        &mut batch,
                        name_utf16,
                        attrs,
                        reparse_tag,
                        eof,
                        alloc,
                        ino,
                        vol_serial,
                    )?;
                }

                if next_entry_offset == 0 {
                    break;
                }
                let step = next_entry_offset as usize;
                if step < hdr_size {
                    break;
                }
                let Some(next) = offset.checked_add(step) else {
                    break;
                };
                if next >= filled_bytes {
                    break;
                }
                offset = next;
            }
            if batch.entries.len() >= CHUNK_ENTRIES {
                if let Some(send) = on_chunk {
                    send(std::mem::take(&mut batch))?;
                    emitted = true;
                }
            }
        }

        Ok(NtQueryOutcome::Done(batch))
    }

    fn read_dir_find_first_fallback(
        path: &Path,
        vol_serial: Option<u64>,
        dir_wide_prefix: &mut Vec<u16>,
        mut on_chunk: Option<&mut ChunkSink<'_>>,
    ) -> Result<DirListingBatch, ScanError> {
        let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
        let find = {
            let guard = WidePrefixGuard::new(dir_wide_prefix);
            guard.buf.push(b'*' as u16);
            guard.buf.push(0);
            let raw = unsafe {
                FindFirstFileExW(
                    guard.buf.as_ptr(),
                    FindExInfoBasic,
                    std::ptr::addr_of_mut!(data).cast(),
                    FindExSearchNameMatch,
                    ptr::null(),
                    FIND_FIRST_EX_LARGE_FETCH,
                )
            };
            OwnedFindHandle::new(raw)
        };

        let Some(find) = find else {
            let code = unsafe { windows_sys::Win32::Foundation::GetLastError() };
            if code == ERROR_FILE_NOT_FOUND || code == ERROR_NO_MORE_FILES {
                return Ok(DirListingBatch::new());
            }
            return Err(map_win32_error(path, code));
        };

        let mut batch = DirListingBatch::new();
        loop {
            let name_len_u16 = data
                .cFileName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(data.cFileName.len());
            let name_utf16 = &data.cFileName[..name_len_u16];
            if !is_dot_entry_utf16(name_utf16) {
                let attrs = data.dwFileAttributes;
                let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;
                let is_reparse = is_reparse_attributes(attrs);
                let reparse_tag = if is_reparse { data.dwReserved0 } else { 0 };
                let is_surrogate_reparse =
                    is_reparse && is_name_surrogate_reparse_tag(reparse_tag);
                let is_symlink = is_surrogate_reparse && is_symlink_reparse_tag(reparse_tag);
                let is_cloud = is_cloud_only_attributes(attrs);
                let logical = if is_dir {
                    0
                } else {
                    file_size_from_parts(data.nFileSizeHigh, data.nFileSizeLow)
                };
                let allocated = if is_dir || is_symlink || is_cloud {
                    0
                } else if is_compressed_or_sparse(attrs) {
                    query_compressed_size_in_dir(dir_wide_prefix, name_utf16, logical)
                } else {
                    logical
                };
                let entry_idx = batch.entries.len() as u32;
                let (name_offset, name_len, invalid_surrogate) =
                    push_utf16_name(&mut batch.names, name_utf16)?;
                if invalid_surrogate {
                    batch.record_raw_os_name(
                        entry_idx,
                        RawOsName::WindowsWide(name_utf16.to_vec()),
                    );
                }
                batch.entries.push(CompactDirEntry {
                    name_offset,
                    name_len,
                    is_dir,
                    is_symlink,
                    is_reparse_point: is_surrogate_reparse,
                    is_cloud_only: is_cloud,
                    is_special: false,
                    io_error: false,
                    access_denied: false,
                    allocated_bytes: allocated,
                    logical_bytes: logical,
                    file_id: None,
                    dev_id: vol_serial,
                    nlink: 1,
                });
            }

            if batch.entries.len() >= CHUNK_ENTRIES {
                if let Some(send) = &mut on_chunk {
                    send(std::mem::take(&mut batch))?;
                }
            }
            if unsafe { FindNextFileW(find.raw(), &mut data) } == 0 {
                break;
            }
        }

        Ok(batch)
    }

    #[derive(Debug, Default, Clone, Copy)]
    pub struct Win32FsBackend;

    impl Win32FsBackend {
        #[must_use]
        pub const fn new() -> Self {
            Self
        }

        #[allow(clippy::too_many_arguments)]
        fn run_nt_class_with_growth(
            dir_handle: &OwnedWinHandle,
            vol_serial: Option<u64>,
            info_class: u32,
            is_net: bool,
            path: &Path,
            query_buf: &mut Vec<u64>,
            desired_u64_len: usize,
            local_u64_len: usize,
            on_chunk: &mut Option<&mut ChunkSink<'_>>,
        ) -> Result<NtQueryOutcome, ScanError> {
            let res = read_dir_nt_with_class(
                dir_handle,
                vol_serial,
                info_class,
                is_net,
                path,
                &mut query_buf[..desired_u64_len],
                on_chunk,
            )?;
            match res {
                NtQueryOutcome::BufferTooSmall => {
                    if query_buf.len() < NT_QUERY_MAX_U64_LEN {
                        query_buf.resize(NT_QUERY_MAX_U64_LEN, 0u64);
                    }
                    read_dir_nt_with_class(
                        dir_handle,
                        vol_serial,
                        info_class,
                        is_net,
                        path,
                        &mut query_buf[..NT_QUERY_MAX_U64_LEN],
                        on_chunk,
                    )
                }
                NtQueryOutcome::UnsupportedClass { .. }
                    if is_net && desired_u64_len > local_u64_len =>
                {
                    read_dir_nt_with_class(
                        dir_handle,
                        vol_serial,
                        info_class,
                        is_net,
                        path,
                        &mut query_buf[..local_u64_len],
                        on_chunk,
                    )
                }
                other => Ok(other),
            }
        }

        fn classify_open_dir_error(
            path: &Path,
            code: u32,
            is_net: bool,
        ) -> Result<Result<DirListingBatch, ScanError>, ScanError> {
            let err = map_win32_error(path, code);
            if (is_net && is_transient_win32_network_error(code))
                || is_transient_local_lock_error(code)
            {
                Ok(Err(err))
            } else {
                Err(err)
            }
        }

        fn handle_nt_outcome(
            nt_res: NtQueryOutcome,
            share_root: Option<&str>,
            path: &Path,
            vol_serial: Option<u64>,
            wide: &mut Vec<u16>,
            on_chunk: Option<&mut ChunkSink<'_>>,
        ) -> Result<Result<DirListingBatch, ScanError>, ScanError> {
            match nt_res {
                NtQueryOutcome::Done(batch) => Ok(Ok(batch)),
                NtQueryOutcome::TransientNetwork(st) => Ok(Err(ScanError::Io {
                    path: path.to_path_buf(),
                    message: format!("transient network error (NTSTATUS 0x{:08X})", st as u32),
                })),
                NtQueryOutcome::UnsupportedClass { poison_cache } => {
                    if poison_cache {
                        if let Some(root) = share_root {
                            set_cached_strategy(root.to_string(), DIR_STRATEGY_FIND_FIRST);
                        }
                    }
                    read_dir_find_first_fallback(path, vol_serial, wide, on_chunk).map(Ok)
                }
                NtQueryOutcome::BufferTooSmall => {
                    read_dir_find_first_fallback(path, vol_serial, wide, on_chunk).map(Ok)
                }
            }
        }

        #[allow(clippy::too_many_arguments)]
        fn list_directory(
            path: &Path,
            volume_hint: Option<u64>,
            is_network: bool,
            follow_reparse: bool,
            cancel: Option<&CancellationToken>,
            on_retry: Option<&dyn Fn()>,
            mut on_chunk: Option<&mut ChunkSink<'_>>,
        ) -> Result<DirListingBatch, ScanError> {
            let is_net = is_network || is_unc_path(path) || is_remote_drive_path(path);
            let share_root = if is_net {
                Some(extract_volume_root(path).to_ascii_lowercase())
            } else {
                None
            };
            let max_attempts = RETRY_DELAYS_MS.len() + 1;

            for attempt in 0..max_attempts {
                if cancel.is_some_and(CancellationToken::is_stopping) {
                    return Err(ScanError::Cancelled);
                }

                let step = WIDE_PATH_BUF.with(|wide_cell| {
                    NT_QUERY_BUF.with(|query_cell| {
                        let mut wide = wide_cell.borrow_mut();
                        encode_extended_wide(path, &mut wide);

                        let preferred = share_root
                            .as_deref()
                            .map_or(DIR_STRATEGY_EXTD, get_cached_strategy);
                        if preferred == DIR_STRATEGY_FIND_FIRST {
                            wide.pop();
                            if wide.last() != Some(&(b'\\' as u16)) {
                                wide.push(b'\\' as u16);
                            }
                            let eff_vol = volume_hint.or_else(|| {
                                share_root.as_deref().map(synthetic_smb_dev_id)
                            });
                            return read_dir_find_first_fallback(
                                path,
                                eff_vol,
                                &mut wide,
                                on_chunk.as_deref_mut(),
                            )
                            .map(Ok);
                        }

                        let flags = if follow_reparse {
                            FILE_FLAG_BACKUP_SEMANTICS
                        } else {
                            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
                        };
                        let need_handle_info = volume_hint.is_none() && !is_net;
                        let mut dir_handle = OwnedWinHandle::new(unsafe {
                            CreateFileW(
                                wide.as_ptr(),
                                FILE_LIST_DIRECTORY
                                    | SYNCHRONIZE
                                    | if need_handle_info {
                                        FILE_READ_ATTRIBUTES
                                    } else {
                                        0
                                    },
                                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                                ptr::null(),
                                OPEN_EXISTING,
                                flags,
                                ptr::null_mut(),
                            )
                        });
                        if dir_handle.is_none() {
                            let code = unsafe { windows_sys::Win32::Foundation::GetLastError() };
                            if code == ERROR_ACCESS_DENIED && need_handle_info {
                                dir_handle = OwnedWinHandle::new(unsafe {
                                    CreateFileW(
                                        wide.as_ptr(),
                                        FILE_LIST_DIRECTORY | SYNCHRONIZE,
                                        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                                        ptr::null(),
                                        OPEN_EXISTING,
                                        flags,
                                        ptr::null_mut(),
                                    )
                                });
                                if dir_handle.is_none() {
                                    let retry_code =
                                        unsafe { windows_sys::Win32::Foundation::GetLastError() };
                                    return Self::classify_open_dir_error(path, retry_code, is_net);
                                }
                            } else {
                                return Self::classify_open_dir_error(path, code, is_net);
                            }
                        }

                        let Some(dir_handle) = dir_handle else {
                            return Err(ScanError::Io {
                                path: path.to_path_buf(),
                                message: "failed to acquire directory handle".to_string(),
                            });
                        };

                        let vol_serial = volume_hint.or_else(|| {
                            if is_net {
                                return share_root.as_deref().map(synthetic_smb_dev_id);
                            }
                            let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
                            (unsafe { GetFileInformationByHandle(dir_handle.raw(), &mut info) } != 0)
                                .then_some(u64::from(info.dwVolumeSerialNumber))
                        });

                        wide.pop();
                        if wide.last() != Some(&(b'\\' as u16)) {
                            wide.push(b'\\' as u16);
                        }

                        let mut query_buf = query_cell.borrow_mut();
                        let desired_u64_len = (nt_query_buffer_bytes(is_net) / 8).min(query_buf.len());
                        let local_u64_len = (NT_QUERY_LOCAL_BUF_BYTES / 8).min(query_buf.len());

                        let nt_res = if preferred == DIR_STRATEGY_EXTD {
                            let first = Self::run_nt_class_with_growth(
                                &dir_handle,
                                vol_serial,
                                FILE_ID_EXTD_DIR_INFO_CLASS,
                                is_net,
                                path,
                                &mut query_buf,
                                desired_u64_len,
                                local_u64_len,
                                &mut on_chunk,
                            )?;
                            match first {
                                NtQueryOutcome::Done(batch) => NtQueryOutcome::Done(batch),
                                NtQueryOutcome::TransientNetwork(st) => {
                                    NtQueryOutcome::TransientNetwork(st)
                                }
                                NtQueryOutcome::BufferTooSmall => NtQueryOutcome::UnsupportedClass {
                                    poison_cache: false,
                                },
                                NtQueryOutcome::UnsupportedClass { poison_cache } => {
                                    let second = Self::run_nt_class_with_growth(
                                        &dir_handle,
                                        vol_serial,
                                        FILE_ID_FULL_DIR_INFO_CLASS,
                                        is_net,
                                        path,
                                        &mut query_buf,
                                        desired_u64_len,
                                        local_u64_len,
                                        &mut on_chunk,
                                    )?;
                                    if matches!(second, NtQueryOutcome::Done(_)) && poison_cache {
                                        if let Some(ref root) = share_root {
                                            set_cached_strategy(root.clone(), DIR_STRATEGY_FULL);
                                        }
                                    }
                                    second
                                }
                            }
                        } else {
                            Self::run_nt_class_with_growth(
                                &dir_handle,
                                vol_serial,
                                FILE_ID_FULL_DIR_INFO_CLASS,
                                is_net,
                                path,
                                &mut query_buf,
                                desired_u64_len,
                                local_u64_len,
                                &mut on_chunk,
                            )?
                        };

                        drop(dir_handle);

                        Self::handle_nt_outcome(
                            nt_res,
                            share_root.as_deref(),
                            path,
                            vol_serial,
                            &mut wide,
                            on_chunk.as_deref_mut(),
                        )
                    })
                })?;

                match step {
                    Ok(batch) => return Ok(batch),
                    Err(transient_err) => {
                        let Some(&delay_ms) = RETRY_DELAYS_MS.get(attempt) else {
                            return Err(transient_err);
                        };
                        if let Some(cb) = on_retry {
                            cb();
                        }
                        cooperative_sleep_ms(delay_ms, attempt, cancel)?;
                    }
                }
            }

            Err(ScanError::Io {
                path: path.to_path_buf(),
                message: "directory listing retries exhausted".to_string(),
            })
        }
    }

    fn query_physical_free_space(root_wide: &[u16]) -> Option<(u64, u64)> {
        let mut spc = 0u32;
        let mut bps = 0u32;
        let mut free_clusters = 0u32;
        let mut total_clusters = 0u32;
        let ok_phys = unsafe {
            GetDiskFreeSpaceW(
                root_wide.as_ptr(),
                &mut spc,
                &mut bps,
                &mut free_clusters,
                &mut total_clusters,
            )
        };
        if ok_phys != 0 && spc > 0 && bps > 0 && total_clusters > 0 {
            let cluster_bytes = u64::from(spc).saturating_mul(u64::from(bps));
            Some((
                u64::from(total_clusters).saturating_mul(cluster_bytes),
                u64::from(free_clusters).saturating_mul(cluster_bytes),
            ))
        } else {
            None
        }
    }

    impl FsBackend for Win32FsBackend {
        fn read_dir(&self, path: &Path) -> Result<Vec<DirEntryMeta>, ScanError> {
            self.read_dir_batch(path)
                .map(|batch| batch.into_dir_entries(path))
        }

        fn read_dir_batch(&self, path: &Path) -> Result<DirListingBatch, ScanError> {
            Self::list_directory(path, None, false, true, None, None, None)
        }

        fn read_options(&self, root: &DirEntryMeta, media: DriveMediaType) -> DirReadOptions {
            if media == DriveMediaType::Network {
                return DirReadOptions {
                    volume_hint: root.dev_id,
                    parallel_stat: false,
                    order: MetadataOrder::Native,
                    is_network: true,
                    follow_reparse: false,
                };
            }
            if !matches!(media, DriveMediaType::Ssd | DriveMediaType::Hdd) {
                return DirReadOptions::default();
            }
            DirReadOptions {
                volume_hint: root.dev_id,
                parallel_stat: false,
                order: if media == DriveMediaType::Hdd && is_ntfs(&root.path) {
                    MetadataOrder::NtfsMft
                } else {
                    MetadataOrder::Native
                },
                is_network: false,
                follow_reparse: false,
            }
        }

        fn read_dir_chunked(
            &self,
            path: &Path,
            options: DirReadOptions,
            on_chunk: &mut ChunkSink<'_>,
        ) -> Result<DirListingBatch, ScanError> {
            Self::list_directory(
                path,
                options.volume_hint,
                options.is_network,
                options.follow_reparse,
                None,
                None,
                Some(on_chunk),
            )
        }

        fn read_dir_chunked_ctx(
            &self,
            path: &Path,
            options: DirReadOptions,
            cancel: Option<&CancellationToken>,
            on_retry: Option<&dyn Fn()>,
            on_chunk: &mut ChunkSink<'_>,
        ) -> Result<DirListingBatch, ScanError> {
            Self::list_directory(
                path,
                options.volume_hint,
                options.is_network,
                options.follow_reparse,
                cancel,
                on_retry,
                Some(on_chunk),
            )
        }

        fn stat_root(&self, path: &Path) -> Result<DirEntryMeta, ScanError> {
            self.stat_root_ctx(path, None)
        }

        fn stat_root_ctx(
            &self,
            path: &Path,
            cancel: Option<&CancellationToken>,
        ) -> Result<DirEntryMeta, ScanError> {
            let is_net = is_unc_path(path) || is_remote_drive_path(path);
            let max_attempts = RETRY_DELAYS_MS.len() + 1;
            let mut attrs = INVALID_FILE_ATTRIBUTES;
            let mut last_code = 0u32;
            for attempt in 0..max_attempts {
                if cancel.is_some_and(CancellationToken::is_stopping) {
                    return Err(ScanError::Cancelled);
                }
                attrs = WIDE_PATH_BUF.with(|wide_cell| {
                    let mut wide = wide_cell.borrow_mut();
                    encode_extended_wide(path, &mut wide);
                    unsafe { GetFileAttributesW(wide.as_ptr()) }
                });
                if attrs != INVALID_FILE_ATTRIBUTES {
                    break;
                }
                last_code = unsafe { windows_sys::Win32::Foundation::GetLastError() };
                let retryable = (is_net && is_transient_win32_network_error(last_code))
                    || is_transient_local_lock_error(last_code);
                if !retryable {
                    return Err(map_win32_error(path, last_code));
                }
                let Some(&delay_ms) = RETRY_DELAYS_MS.get(attempt) else {
                    return Err(map_win32_error(path, last_code));
                };
                cooperative_sleep_ms(delay_ms, attempt, cancel)?;
            }
            if attrs == INVALID_FILE_ATTRIBUTES {
                return Err(map_win32_error(path, last_code));
            }
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| path.to_str().unwrap_or("\\"))
                .to_string();
            let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;
            let (file_id, dev_id, nlink) = match query_handle_info(path, is_dir, true) {
                Some((fid, links)) => (Some(fid), Some(fid.dev), links),
                None => (None, None, 1),
            };
            Ok(DirEntryMeta {
                name,
                path: path.to_path_buf(),
                is_dir,
                is_symlink: false,
                is_reparse_point: false,
                is_cloud_only: is_cloud_only_attributes(attrs),
                allocated_bytes: 0,
                logical_bytes: 0,
                file_id,
                dev_id,
                nlink,
                access_denied: false,
            })
        }

        fn volume_stats(&self, path: &Path) -> Result<VolumeStats, ScanError> {
            let root_wide = resolve_volume_guid_path(path)
                .map(|g| to_wide_null(&g))
                .or_else(|| resolve_volume_mount_point_wide(path))
                .unwrap_or_else(|| to_wide_null(&extract_volume_root(path)));
            let mut free_avail = 0u64;
            let mut total = 0u64;
            let mut total_free = 0u64;
            let ok = unsafe {
                GetDiskFreeSpaceExW(
                    root_wide.as_ptr(),
                    &mut free_avail,
                    &mut total,
                    &mut total_free,
                )
            };
            if ok == 0 {
                let code = unsafe { windows_sys::Win32::Foundation::GetLastError() };
                return Err(map_win32_error(path, code));
            }
            let physical_opt = if free_avail != total_free {
                query_physical_free_space(&root_wide)
            } else {
                None
            };
            let (total_bytes, free_bytes, used_bytes) =
                compute_volume_stats_consistent(free_avail, total, total_free, physical_opt);
            Ok(VolumeStats {
                total_bytes,
                free_bytes,
                used_bytes,
                purgeable_bytes: 0,
                other_volumes_bytes: 0,
            })
        }

        fn is_virtual_fs_path(&self, _path: &Path) -> bool {
            false
        }

        fn has_virtual_fs_paths(&self) -> bool {
            false
        }
    }

    #[derive(Debug, Default, Clone, Copy)]
    pub struct Win32DeviceProbe;

    impl Win32DeviceProbe {
        #[must_use]
        pub const fn new() -> Self {
            Self
        }

        fn open_volume(path: &Path) -> Option<OwnedWinHandle> {
            let dev = resolve_volume_guid_path(path)
                .map(|g| g.trim_end_matches('\\').to_string())
                .or_else(|| extract_volume_device_path(path))?;
            let wide = to_wide_null(&dev);
            OwnedWinHandle::new(unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    ptr::null(),
                    OPEN_EXISTING,
                    0,
                    ptr::null_mut(),
                )
            })
        }
    }

    impl DeviceProbe for Win32DeviceProbe {
        fn probe_media_type(&self, path: &Path) -> DriveMediaType {
            if is_unc_path(path) || is_remote_drive_path(path) {
                return DriveMediaType::Network;
            }
            let Some(handle) = Self::open_volume(path) else {
                return DriveMediaType::Unknown;
            };
            let query = STORAGE_PROPERTY_QUERY {
                PropertyId: StorageDeviceSeekPenaltyProperty,
                QueryType: PropertyStandardQuery,
                AdditionalParameters: [0],
            };
            let mut desc: DEVICE_SEEK_PENALTY_DESCRIPTOR = unsafe { std::mem::zeroed() };
            let mut returned = 0u32;
            let ok = unsafe {
                DeviceIoControl(
                    handle.raw(),
                    IOCTL_STORAGE_QUERY_PROPERTY,
                    std::ptr::addr_of!(query).cast(),
                    std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
                    std::ptr::addr_of_mut!(desc).cast(),
                    std::mem::size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32,
                    &mut returned,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                DriveMediaType::Unknown
            } else {
                seek_penalty_to_media_type(desc.IncursSeekPenalty != 0)
            }
        }

        fn physical_disk_id(&self, path: &Path) -> String {
            let Some(handle) = Self::open_volume(path) else {
                return extract_volume_root(path);
            };
            #[repr(C)]
            struct MultiDiskExtents {
                base: VOLUME_DISK_EXTENTS,
                extra: [u64; 96],
            }
            let mut extents: MultiDiskExtents = unsafe { std::mem::zeroed() };
            let mut returned = 0u32;
            let ok = unsafe {
                DeviceIoControl(
                    handle.raw(),
                    IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
                    ptr::null(),
                    0,
                    std::ptr::addr_of_mut!(extents).cast(),
                    std::mem::size_of::<MultiDiskExtents>() as u32,
                    &mut returned,
                    ptr::null_mut(),
                )
            };
            if ok == 0 || extents.base.NumberOfDiskExtents == 0 {
                return extract_volume_root(path);
            }
            let count = (extents.base.NumberOfDiskExtents as usize).min(32);
            let extents_ptr = std::ptr::addr_of!(extents.base.Extents[0]);
            let mut disk_nums = Vec::with_capacity(count);
            for i in 0..count {
                let ext = unsafe { ptr::read_unaligned(extents_ptr.add(i)) };
                disk_nums.push(ext.DiskNumber);
            }
            format_physical_disk_ids(&disk_nums).unwrap_or_else(|| extract_volume_root(path))
        }
    }

    
}

#[cfg(windows)]
pub use imp::{Win32DeviceProbe, Win32FsBackend};


