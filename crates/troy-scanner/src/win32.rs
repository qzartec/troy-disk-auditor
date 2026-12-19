//! Windows filesystem backend, device probe, and portable Win32 metadata helpers.

use std::path::Path;

use troy_model::DriveMediaType;

/// Win32 file attribute bit constants (duplicated as pure constants for cross-OS tests).
pub const ATTR_DIRECTORY: u32 = 0x0000_0010;
pub const ATTR_SPARSE_FILE: u32 = 0x0000_0200;
pub const ATTR_REPARSE_POINT: u32 = 0x0000_0400;
pub const ATTR_COMPRESSED: u32 = 0x0000_0800;
pub const ATTR_OFFLINE: u32 = 0x0000_1000;
pub const ATTR_RECALL_ON_OPEN: u32 = 0x0004_0000;
pub const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

/// Win32 reparse tag constants.
pub const REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
pub const REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

/// Adds the Win32 extended-length prefix (`\\?\` or `\\?\UNC\`) so paths longer
/// than `MAX_PATH` (260 chars) work reliably with `FindFirstFileExW`.
#[must_use]
pub fn to_extended_length_path(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    if raw.starts_with("\\\\?\\") {
        return raw;
    }
    if let Some(unc_tail) = raw.strip_prefix("\\\\") {
        return format!("\\\\?\\UNC\\{unc_tail}");
    }
    format!("\\\\?\\{raw}")
}

/// Returns `true` if `attrs` marks a cloud-only placeholder file (e.g. OneDrive Files On-Demand).
#[must_use]
pub const fn is_cloud_only_attributes(attrs: u32) -> bool {
    (attrs & (ATTR_OFFLINE | ATTR_RECALL_ON_DATA_ACCESS | ATTR_RECALL_ON_OPEN)) != 0
}

/// Returns `true` if `attrs` has the reparse point bit set.
#[must_use]
pub const fn is_reparse_attributes(attrs: u32) -> bool {
    (attrs & ATTR_REPARSE_POINT) != 0
}

/// Returns `true` if `attrs` indicates a compressed or sparse file.
#[must_use]
pub const fn is_compressed_or_sparse(attrs: u32) -> bool {
    (attrs & (ATTR_COMPRESSED | ATTR_SPARSE_FILE)) != 0
}

/// Returns `true` if `tag` is `IO_REPARSE_TAG_SYMLINK`.
#[must_use]
pub const fn is_symlink_reparse_tag(tag: u32) -> bool {
    tag == REPARSE_TAG_SYMLINK
}

/// Returns `true` if `tag` is `IO_REPARSE_TAG_MOUNT_POINT` (junction or mounted volume).
#[must_use]
pub const fn is_mount_point_reparse_tag(tag: u32) -> bool {
    tag == REPARSE_TAG_MOUNT_POINT
}

/// Returns `true` if `tag` is one of Microsoft's OneDrive/Cloud placeholder tags (`0x9000_x01A`).
#[must_use]
pub const fn is_cloud_reparse_tag(tag: u32) -> bool {
    (tag & 0xFFFF_0FFF) == 0x9000_001A
}

/// Combines `(high, low)` 32-bit file size parts into a 64-bit byte count.
#[must_use]
pub const fn file_size_from_parts(high: u32, low: u32) -> u64 {
    ((high as u64) << 32) | (low as u64)
}

/// Combines `(high, low)` 32-bit Win32 file index parts into a 128-bit identity value.
#[must_use]
pub const fn file_index_from_parts(high: u32, low: u32) -> u128 {
    ((high as u128) << 32) | (low as u128)
}

/// Rounds `size` up to a multiple of `cluster_size`.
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

/// Extracts a volume root suitable for `GetDiskFreeSpaceExW` (e.g. `C:\`).
#[must_use]
pub fn extract_volume_root(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    let trimmed = raw
        .strip_prefix("\\\\?\\UNC\\")
        .map_or_else(|| raw.strip_prefix("\\\\?\\").unwrap_or(&raw).to_string(), |s| {
            format!("\\\\{s}")
        });
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return format!("{}:\\", (bytes[0] as char).to_ascii_uppercase());
    }
    if let Some(rest) = trimmed.strip_prefix("\\\\") {
        let mut parts = rest.split('\\');
        if let (Some(server), Some(share)) = (parts.next(), parts.next()) {
            if !server.is_empty() && !share.is_empty() {
                return format!("\\\\{server}\\{share}\\");
            }
        }
    }
    trimmed
}

/// Extracts a Win32 device namespace path for a drive-letter path (e.g. `C:\foo` → `\\.\C:`).
#[must_use]
pub fn extract_volume_device_path(path: &Path) -> Option<String> {
    let root = extract_volume_root(path);
    let bytes = root.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some(format!("\\\\.\\{}:", (bytes[0] as char).to_ascii_uppercase()))
    } else {
        None
    }
}

/// Converts `DEVICE_SEEK_PENALTY_DESCRIPTOR::IncursSeekPenalty` into [`DriveMediaType`].
#[must_use]
pub const fn seek_penalty_to_media_type(incurs_seek_penalty: bool) -> DriveMediaType {
    if incurs_seek_penalty {
        DriveMediaType::Hdd
    } else {
        DriveMediaType::Ssd
    }
}

/// Formats a Windows physical drive number into a stable scheduler disk ID.
#[must_use]
pub fn format_physical_disk_id(disk_number: u32) -> String {
    format!("PhysicalDrive{disk_number}")
}

/// Returns `true` for directory navigation pseudo-entries (`.` and `..`).
#[must_use]
pub fn is_dot_entry(name: &str) -> bool {
    name == "." || name == ".."
}

#[cfg(windows)]
mod imp {
    use std::cell::RefCell;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;

    use troy_model::DriveMediaType;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES,
        ERROR_PATH_NOT_FOUND, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW,
        FindNextFileW, GetCompressedFileSizeW, GetDiskFreeSpaceExW, GetFileAttributesW,
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FIND_FIRST_EX_LARGE_FETCH, INVALID_FILE_ATTRIBUTES,
        INVALID_FILE_SIZE, OPEN_EXISTING, WIN32_FIND_DATAW,
    };
    use windows_sys::Win32::System::Ioctl::{
        PropertyStandardQuery, StorageDeviceSeekPenaltyProperty, DEVICE_SEEK_PENALTY_DESCRIPTOR,
        IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_PROPERTY_QUERY, VOLUME_DISK_EXTENTS,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    use super::{
        extract_volume_device_path, extract_volume_root, file_index_from_parts,
        file_size_from_parts, format_physical_disk_id, is_cloud_only_attributes,
        is_cloud_reparse_tag, is_compressed_or_sparse, is_reparse_attributes,
        is_symlink_reparse_tag, seek_penalty_to_media_type,
    };
    use crate::traits::{
        CompactDirEntry, DeviceProbe, DirEntryMeta, DirListingBatch, FileIdentity, FsBackend,
        ScanError, VolumeStats,
    };

    const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;

    // Directory access rights for NtQueryDirectoryFile.
    const FILE_LIST_DIRECTORY: u32 = 0x0000_0001;
    const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
    const SYNCHRONIZE: u32 = 0x0010_0000;

    // NTSTATUS values returned by NtQueryDirectoryFile.
    const STATUS_SUCCESS: i32 = 0;
    const STATUS_BUFFER_OVERFLOW: i32 = -2_147_483_643; // 0x8000_0005
    const STATUS_NO_MORE_FILES: i32 = -2_147_483_642; // 0x8000_0006
    const STATUS_NOT_IMPLEMENTED: i32 = -1_073_741_822; // 0xC000_0002
    const STATUS_INVALID_INFO_CLASS: i32 = -1_073_741_821; // 0xC000_0003
    const STATUS_INVALID_PARAMETER: i32 = -1_073_741_811; // 0xC000_000D
    const STATUS_NO_SUCH_FILE: i32 = -1_073_741_809; // 0xC000_000F
    const STATUS_INVALID_DEVICE_REQUEST: i32 = -1_073_741_808; // 0xC000_0010
    const STATUS_ACCESS_DENIED: i32 = -1_073_741_790; // 0xC000_0022
    const STATUS_NOT_SUPPORTED: i32 = -1_073_741_637; // 0xC000_00BB

    // FILE_INFORMATION_CLASS values for NtQueryDirectoryFile.
    const FILE_ID_FULL_DIR_INFO_CLASS: u32 = 38;
    const FILE_ID_EXTD_DIR_INFO_CLASS: u32 = 60;

    // 64 KiB (8192 * 8 bytes) 8-byte-aligned buffer reused per worker thread.
    const NT_QUERY_BUF_U64_LEN: usize = 8192;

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

    #[inline]
    fn is_dot_entry_utf16(utf16: &[u16]) -> bool {
        matches!(utf16, [0x002E] | [0x002E, 0x002E])
    }

    /// Decodes a UTF-16 slice directly into `buf`, using a zero-allocation ASCII
    /// fast path for the vast majority of filenames.
    #[inline]
    fn push_utf16_name(buf: &mut String, utf16: &[u16]) -> (u32, u16) {
        let start = buf.len();
        if utf16.iter().all(|&c| c < 0x80) {
            buf.reserve(utf16.len());
            // SAFETY: every code unit is strictly `< 0x80` (valid single-byte UTF-8).
            let bytes = unsafe { buf.as_mut_vec() };
            for &c in utf16 {
                bytes.push(c as u8);
            }
        } else {
            for ch in std::char::decode_utf16(utf16.iter().copied()) {
                buf.push(ch.unwrap_or(char::REPLACEMENT_CHARACTER));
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
        (start as u32, len as u16)
    }

    /// Encodes `path` into `buf` with Win32 extended-length prefix (`\\?\` or `\\?\UNC\`),
    /// normalizing `/` to `\` and appending a NUL terminator without heap allocations.
    fn encode_extended_wide(path: &Path, buf: &mut Vec<u16>) {
        buf.clear();
        let norm = |c: u16| if c == b'/' as u16 { b'\\' as u16 } else { c };
        let mut iter = path.as_os_str().encode_wide();
        let mut head = [0u16; 4];
        let mut head_len = 0usize;
        while head_len < 4 {
            match iter.next() {
                Some(c) => {
                    head[head_len] = c;
                    head_len += 1;
                }
                None => break,
            }
        }

        let starts_ext = head_len == 4
            && norm(head[0]) == b'\\' as u16
            && norm(head[1]) == b'\\' as u16
            && head[2] == b'?' as u16
            && norm(head[3]) == b'\\' as u16;

        let starts_unc = !starts_ext
            && head_len >= 2
            && norm(head[0]) == b'\\' as u16
            && norm(head[1]) == b'\\' as u16;

        let starts_drive = !starts_ext
            && !starts_unc
            && head_len >= 2
            && head[0] <= 0x7F
            && (head[0] as u8).is_ascii_alphabetic()
            && head[1] == b':' as u16;

        if starts_unc {
            for &b in b"\\\\?\\UNC\\" {
                buf.push(u16::from(b));
            }
            for &c in &head[2..head_len] {
                buf.push(norm(c));
            }
        } else {
            if starts_drive {
                for &b in b"\\\\?\\" {
                    buf.push(u16::from(b));
                }
            }
            for &c in &head[..head_len] {
                buf.push(norm(c));
            }
        }
        for c in iter {
            buf.push(norm(c));
        }

        // Drive-root paths like `\\?\C:` must end with `\` so CreateFileW opens
        // the root directory rather than the raw volume device.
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
        } else {
            ScanError::Io {
                path: path.to_path_buf(),
                message: format!("win32 error {code}"),
            }
        }
    }

    fn query_handle_info(path: &Path, is_dir: bool) -> Option<(FileIdentity, u32)> {
        let mut wide = Vec::with_capacity(260);
        encode_extended_wide(path, &mut wide);
        let flags = if is_dir {
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
        } else {
            FILE_FLAG_OPEN_REPARSE_POINT
        };
        let handle: HANDLE = unsafe {
            CreateFileW(
                wide.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                ptr::null(),
                OPEN_EXISTING,
                flags,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetFileInformationByHandle(handle, &mut info) };
        unsafe { CloseHandle(handle) };
        if ok == 0 {
            return None;
        }
        let dev = u64::from(info.dwVolumeSerialNumber);
        let ino = file_index_from_parts(info.nFileIndexHigh, info.nFileIndexLow);
        Some((FileIdentity::new(dev, ino), info.nNumberOfLinks))
    }

    /// Queries physical compressed/sparse size by temporarily appending `name_utf16`
    /// onto `dir_wide` (which already contains `\\?\...\dir\` without trailing NUL).
    fn query_compressed_size_in_dir(dir_wide: &mut Vec<u16>, name_utf16: &[u16], fallback: u64) -> u64 {
        let base_len = dir_wide.len();
        dir_wide.extend_from_slice(name_utf16);
        dir_wide.push(0);
        let mut high = 0u32;
        let low = unsafe { GetCompressedFileSizeW(dir_wide.as_ptr(), &mut high) };
        dir_wide.truncate(base_len);
        if low == INVALID_FILE_SIZE {
            let err = unsafe { windows_sys::Win32::Foundation::GetLastError() };
            if err != 0 {
                return fallback;
            }
        }
        file_size_from_parts(high, low)
    }

    #[inline]
    fn resolve_allocated_bytes(
        attrs: u32,
        zero_alloc: bool,
        logical: u64,
        alloc_raw: u64,
        dir_wide: &mut Vec<u16>,
        name_utf16: &[u16],
    ) -> u64 {
        if zero_alloc {
            0
        } else if is_compressed_or_sparse(attrs) {
            query_compressed_size_in_dir(dir_wide, name_utf16, logical)
        } else if alloc_raw >= logical {
            alloc_raw
        } else {
            // MFT-resident small files on NTFS report AllocationSize == 0;
            // fall back to logical size so allocated >= logical remains consistent.
            logical
        }
    }

    fn read_dir_nt_with_class(
        dir_handle: HANDLE,
        vol_serial: Option<u64>,
        info_class: u32,
        path: &Path,
        dir_wide_prefix: &mut Vec<u16>,
        query_buf: &mut [u64],
    ) -> Result<Option<DirListingBatch>, ScanError> {
        let mut batch = DirListingBatch::new();
        let buf_bytes = std::mem::size_of_val(query_buf) as u32;
        let mut restart = 1u8;

        loop {
            let mut iosb = IoStatusBlock {
                status_or_pointer: 0,
                information: 0,
            };
            let status = unsafe {
                NtQueryDirectoryFile(
                    dir_handle,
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

            if status == STATUS_NO_MORE_FILES || status == STATUS_NO_SUCH_FILE {
                break;
            }
            if status == STATUS_NOT_IMPLEMENTED
                || status == STATUS_INVALID_INFO_CLASS
                || status == STATUS_NOT_SUPPORTED
                || status == STATUS_INVALID_PARAMETER
                || status == STATUS_INVALID_DEVICE_REQUEST
                || (status == STATUS_BUFFER_OVERFLOW && iosb.information == 0)
            {
                return Ok(None);
            }
            if status == STATUS_ACCESS_DENIED {
                return Err(ScanError::AccessDenied {
                    path: path.to_path_buf(),
                });
            }
            if (status != STATUS_SUCCESS && status != STATUS_BUFFER_OVERFLOW)
                || iosb.information == 0
            {
                return Err(ScanError::Io {
                    path: path.to_path_buf(),
                    message: format!("NtQueryDirectoryFile failed with NTSTATUS 0x{:08X}", status as u32),
                });
            }

            let filled_bytes = iosb.information.min(buf_bytes as usize);
            let base_ptr = query_buf.as_ptr().cast::<u8>();
            let mut offset = 0usize;

            loop {
                if info_class == FILE_ID_EXTD_DIR_INFO_CLASS {
                    let hdr_size = std::mem::size_of::<FileIdExtdDirInfoHeader>();
                    if offset.checked_add(hdr_size).is_none_or(|end| end > filled_bytes) {
                        break;
                    }
                    // SAFETY: `offset + hdr_size <= filled_bytes` was verified above.
                    let hdr = unsafe {
                        ptr::read_unaligned(base_ptr.add(offset).cast::<FileIdExtdDirInfoHeader>())
                    };
                    let name_bytes = hdr.file_name_length as usize;
                    let name_start = offset + hdr_size;
                    if name_bytes >= 2
                        && (name_start & 1) == 0
                        && name_start
                            .checked_add(name_bytes)
                            .is_some_and(|end| end <= filled_bytes)
                    {
                        let name_u16_len = name_bytes / 2;
                        let name_ptr = unsafe { base_ptr.add(name_start).cast::<u16>() };
                        // SAFETY: `name_start` is 2-byte aligned and bounds-checked above.
                        let name_utf16 = unsafe { std::slice::from_raw_parts(name_ptr, name_u16_len) };
                        if !is_dot_entry_utf16(name_utf16) {
                            let attrs = hdr.file_attributes;
                            let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;
                            let is_reparse = is_reparse_attributes(attrs);
                            let reparse_tag = if is_reparse { hdr.reparse_point_tag } else { 0 };
                            let is_symlink = is_reparse && is_symlink_reparse_tag(reparse_tag);
                            let is_cloud = is_cloud_only_attributes(attrs)
                                || (is_reparse && is_cloud_reparse_tag(reparse_tag));
                            let logical = if is_dir { 0 } else { hdr.end_of_file.max(0) as u64 };
                            let alloc_raw = hdr.allocation_size.max(0) as u64;
                            let allocated = resolve_allocated_bytes(
                                attrs,
                                is_dir || is_symlink || is_cloud,
                                logical,
                                alloc_raw,
                                dir_wide_prefix,
                                name_utf16,
                            );
                            let ino = u128::from_le_bytes(hdr.file_id);
                            let (file_id, nlink) =
                                if !is_dir && !is_symlink && !is_cloud && ino != 0 {
                                    (vol_serial.map(|dev| FileIdentity::new(dev, ino)), 0)
                                } else {
                                    (None, 1)
                                };
                            let (name_offset, name_len) = push_utf16_name(&mut batch.names, name_utf16);
                            batch.entries.push(CompactDirEntry {
                                name_offset,
                                name_len,
                                is_dir,
                                is_symlink,
                                is_reparse_point: is_reparse,
                                is_cloud_only: is_cloud,
                                access_denied: false,
                                allocated_bytes: allocated,
                                logical_bytes: logical,
                                file_id,
                                dev_id: vol_serial,
                                nlink,
                            });
                        }
                    }
                    if hdr.next_entry_offset == 0 {
                        break;
                    }
                    let Some(next) = offset.checked_add(hdr.next_entry_offset as usize) else {
                        break;
                    };
                    offset = next;
                } else {
                    let hdr_size = std::mem::size_of::<FileIdFullDirInfoHeader>();
                    if offset.checked_add(hdr_size).is_none_or(|end| end > filled_bytes) {
                        break;
                    }
                    // SAFETY: `offset + hdr_size <= filled_bytes` was verified above.
                    let hdr = unsafe {
                        ptr::read_unaligned(base_ptr.add(offset).cast::<FileIdFullDirInfoHeader>())
                    };
                    let name_bytes = hdr.file_name_length as usize;
                    let name_start = offset + hdr_size;
                    if name_bytes >= 2
                        && (name_start & 1) == 0
                        && name_start
                            .checked_add(name_bytes)
                            .is_some_and(|end| end <= filled_bytes)
                    {
                        let name_u16_len = name_bytes / 2;
                        let name_ptr = unsafe { base_ptr.add(name_start).cast::<u16>() };
                        let name_utf16 = unsafe { std::slice::from_raw_parts(name_ptr, name_u16_len) };
                        if !is_dot_entry_utf16(name_utf16) {
                            let attrs = hdr.file_attributes;
                            let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;
                            let is_reparse = is_reparse_attributes(attrs);
                            let reparse_tag = if is_reparse { hdr.ea_size } else { 0 };
                            let is_symlink = is_reparse && is_symlink_reparse_tag(reparse_tag);
                            let is_cloud = is_cloud_only_attributes(attrs)
                                || (is_reparse && is_cloud_reparse_tag(reparse_tag));
                            let logical = if is_dir { 0 } else { hdr.end_of_file.max(0) as u64 };
                            let alloc_raw = hdr.allocation_size.max(0) as u64;
                            let allocated = resolve_allocated_bytes(
                                attrs,
                                is_dir || is_symlink || is_cloud,
                                logical,
                                alloc_raw,
                                dir_wide_prefix,
                                name_utf16,
                            );
                            let ino = (hdr.file_id as u64) as u128;
                            let (file_id, nlink) =
                                if !is_dir && !is_symlink && !is_cloud && ino != 0 {
                                    (vol_serial.map(|dev| FileIdentity::new(dev, ino)), 0)
                                } else {
                                    (None, 1)
                                };
                            let (name_offset, name_len) = push_utf16_name(&mut batch.names, name_utf16);
                            batch.entries.push(CompactDirEntry {
                                name_offset,
                                name_len,
                                is_dir,
                                is_symlink,
                                is_reparse_point: is_reparse,
                                is_cloud_only: is_cloud,
                                access_denied: false,
                                allocated_bytes: allocated,
                                logical_bytes: logical,
                                file_id,
                                dev_id: vol_serial,
                                nlink,
                            });
                        }
                    }
                    if hdr.next_entry_offset == 0 {
                        break;
                    }
                    let Some(next) = offset.checked_add(hdr.next_entry_offset as usize) else {
                        break;
                    };
                    offset = next;
                }
            }
        }

        Ok(Some(batch))
    }

    /// Fallback enumerator using `FindFirstFileExW` for filesystems (e.g. FAT32/exFAT/old SMB)
    /// that do not support `FileIdExtdDirectoryInformation` or `FileIdFullDirectoryInformation`.
    fn read_dir_find_first_fallback(
        path: &Path,
        vol_serial: Option<u64>,
        dir_wide_prefix: &mut Vec<u16>,
    ) -> Result<DirListingBatch, ScanError> {
        let base_len = dir_wide_prefix.len();
        dir_wide_prefix.push(b'*' as u16);
        dir_wide_prefix.push(0);

        let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
        let find = unsafe {
            FindFirstFileExW(
                dir_wide_prefix.as_ptr(),
                FindExInfoBasic,
                std::ptr::addr_of_mut!(data).cast(),
                FindExSearchNameMatch,
                ptr::null(),
                FIND_FIRST_EX_LARGE_FETCH,
            )
        };
        dir_wide_prefix.truncate(base_len);

        if find == INVALID_HANDLE_VALUE {
            let code = unsafe { windows_sys::Win32::Foundation::GetLastError() };
            if code == ERROR_FILE_NOT_FOUND || code == ERROR_NO_MORE_FILES {
                return Ok(DirListingBatch::new());
            }
            return Err(map_win32_error(path, code));
        }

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
                let is_symlink = is_reparse && is_symlink_reparse_tag(reparse_tag);
                let is_cloud = is_cloud_only_attributes(attrs)
                    || (is_reparse && is_cloud_reparse_tag(reparse_tag));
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
                let (name_offset, name_len) = push_utf16_name(&mut batch.names, name_utf16);
                batch.entries.push(CompactDirEntry {
                    name_offset,
                    name_len,
                    is_dir,
                    is_symlink,
                    is_reparse_point: is_reparse,
                    is_cloud_only: is_cloud,
                    access_denied: false,
                    allocated_bytes: allocated,
                    logical_bytes: logical,
                    file_id: None,
                    dev_id: vol_serial,
                    nlink: 1,
                });
            }

            if unsafe { FindNextFileW(find, &mut data) } == 0 {
                break;
            }
        }

        unsafe { FindClose(find) };
        Ok(batch)
    }

    /// Real Windows [`FsBackend`] using `NtQueryDirectoryFile` (`FileIdExtdDirectoryInformation`
    /// / `FileIdFullDirectoryInformation`) with zero per-file `CreateFileW` overhead and
    /// automatic fallback to `FindFirstFileExW` on filesystems without File ID support.
    #[derive(Debug, Default, Clone, Copy)]
    pub struct Win32FsBackend;

    impl Win32FsBackend {
        #[must_use]
        pub const fn new() -> Self {
            Self
        }
    }

    impl FsBackend for Win32FsBackend {
        fn read_dir(&self, path: &Path) -> Result<Vec<DirEntryMeta>, ScanError> {
            self.read_dir_batch(path)
                .map(|batch| batch.into_dir_entries(path))
        }

        fn read_dir_batch(&self, path: &Path) -> Result<DirListingBatch, ScanError> {
            WIDE_PATH_BUF.with(|wide_cell| {
                NT_QUERY_BUF.with(|query_cell| {
                    let mut wide = wide_cell.borrow_mut();
                    encode_extended_wide(path, &mut wide);

                    let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
                    let mut dir_handle: HANDLE = unsafe {
                        CreateFileW(
                            wide.as_ptr(),
                            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                            ptr::null(),
                            OPEN_EXISTING,
                            flags,
                            ptr::null_mut(),
                        )
                    };
                    if dir_handle == INVALID_HANDLE_VALUE {
                        let code = unsafe { windows_sys::Win32::Foundation::GetLastError() };
                        if code == ERROR_ACCESS_DENIED {
                            // Retry with minimal list permission in case READ_ATTRIBUTES is denied.
                            dir_handle = unsafe {
                                CreateFileW(
                                    wide.as_ptr(),
                                    FILE_LIST_DIRECTORY | SYNCHRONIZE,
                                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                                    ptr::null(),
                                    OPEN_EXISTING,
                                    flags,
                                    ptr::null_mut(),
                                )
                            };
                            if dir_handle == INVALID_HANDLE_VALUE {
                                let retry_code =
                                    unsafe { windows_sys::Win32::Foundation::GetLastError() };
                                return Err(map_win32_error(path, retry_code));
                            }
                        } else {
                            return Err(map_win32_error(path, code));
                        }
                    }

                    // Query the volume serial once per directory on the already-open handle.
                    let mut handle_info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
                    let vol_serial = if unsafe {
                        GetFileInformationByHandle(dir_handle, &mut handle_info)
                    } != 0
                    {
                        Some(u64::from(handle_info.dwVolumeSerialNumber))
                    } else {
                        None
                    };

                    // Prepare `wide` as `\\?\...\dir\` (without NUL) for rare compressed/sparse queries
                    // or fallback wildcard searches.
                    wide.pop(); // remove NUL
                    if wide.last() != Some(&(b'\\' as u16)) {
                        wide.push(b'\\' as u16);
                    }

                    let mut query_buf = query_cell.borrow_mut();
                    let nt_res = match read_dir_nt_with_class(
                        dir_handle,
                        vol_serial,
                        FILE_ID_EXTD_DIR_INFO_CLASS,
                        path,
                        &mut wide,
                        &mut query_buf,
                    ) {
                        Ok(Some(batch)) => Ok(Some(batch)),
                        Ok(None) => read_dir_nt_with_class(
                            dir_handle,
                            vol_serial,
                            FILE_ID_FULL_DIR_INFO_CLASS,
                            path,
                            &mut wide,
                            &mut query_buf,
                        ),
                        Err(e) => Err(e),
                    };

                    unsafe { CloseHandle(dir_handle) };

                    match nt_res {
                        Ok(Some(batch)) => Ok(batch),
                        Ok(None) => read_dir_find_first_fallback(path, vol_serial, &mut wide),
                        Err(e) => Err(e),
                    }
                })
            })
        }

        fn stat_root(&self, path: &Path) -> Result<DirEntryMeta, ScanError> {
            let attrs = WIDE_PATH_BUF.with(|wide_cell| {
                let mut wide = wide_cell.borrow_mut();
                encode_extended_wide(path, &mut wide);
                unsafe { GetFileAttributesW(wide.as_ptr()) }
            });
            if attrs == INVALID_FILE_ATTRIBUTES {
                let code = unsafe { windows_sys::Win32::Foundation::GetLastError() };
                return Err(map_win32_error(path, code));
            }
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| path.to_str().unwrap_or("\\"))
                .to_string();
            let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;
            let (file_id, dev_id, nlink) = match query_handle_info(path, is_dir) {
                Some((fid, links)) => (Some(fid), Some(fid.dev), links),
                None => (None, None, 1),
            };
            Ok(DirEntryMeta {
                name,
                path: path.to_path_buf(),
                is_dir,
                is_symlink: false,
                is_reparse_point: is_reparse_attributes(attrs),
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
            let root = extract_volume_root(path);
            let wide = to_wide_null(&root);
            let mut free_avail = 0u64;
            let mut total = 0u64;
            let mut total_free = 0u64;
            let ok = unsafe {
                GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_avail, &mut total, &mut total_free)
            };
            if ok == 0 {
                let code = unsafe { windows_sys::Win32::Foundation::GetLastError() };
                return Err(map_win32_error(path, code));
            }
            Ok(VolumeStats {
                total_bytes: total,
                free_bytes: total_free,
                used_bytes: total.saturating_sub(total_free),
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

    /// Real Windows [`DeviceProbe`] using `IOCTL_STORAGE_QUERY_PROPERTY` and
    /// `IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS`.
    #[derive(Debug, Default, Clone, Copy)]
    pub struct Win32DeviceProbe;

    impl Win32DeviceProbe {
        #[must_use]
        pub const fn new() -> Self {
            Self
        }

        fn open_volume(path: &Path) -> Option<HANDLE> {
            let dev = extract_volume_device_path(path)?;
            let wide = to_wide_null(&dev);
            let handle = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    ptr::null(),
                    OPEN_EXISTING,
                    0,
                    ptr::null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                None
            } else {
                Some(handle)
            }
        }
    }

    impl DeviceProbe for Win32DeviceProbe {
        fn probe_media_type(&self, path: &Path) -> DriveMediaType {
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
                    handle,
                    IOCTL_STORAGE_QUERY_PROPERTY,
                    std::ptr::addr_of!(query).cast(),
                    std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
                    std::ptr::addr_of_mut!(desc).cast(),
                    std::mem::size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32,
                    &mut returned,
                    ptr::null_mut(),
                )
            };
            unsafe { CloseHandle(handle) };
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
            // Room for multiple extents (e.g. Storage Spaces / spanned dynamic volumes)
            // so DeviceIoControl doesn't fail with ERROR_MORE_DATA.
            #[repr(C)]
            struct MultiDiskExtents {
                base: VOLUME_DISK_EXTENTS,
                extra: [u64; 24],
            }
            let mut extents: MultiDiskExtents = unsafe { std::mem::zeroed() };
            let mut returned = 0u32;
            let ok = unsafe {
                DeviceIoControl(
                    handle,
                    IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
                    ptr::null(),
                    0,
                    std::ptr::addr_of_mut!(extents).cast(),
                    std::mem::size_of::<MultiDiskExtents>() as u32,
                    &mut returned,
                    ptr::null_mut(),
                )
            };
            unsafe { CloseHandle(handle) };
            if ok == 0 || extents.base.NumberOfDiskExtents == 0 {
                extract_volume_root(path)
            } else {
                format_physical_disk_id(extents.base.Extents[0].DiskNumber)
            }
        }
    }
}

#[cfg(windows)]
pub use imp::{Win32DeviceProbe, Win32FsBackend};


