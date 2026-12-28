use std::collections::{HashMap, HashSet};
use std::path::Path;

use troy_model::DriveMediaType;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountEntry {
    pub mount_id: u64,
    pub parent_id: u64,
    pub major: u32,
    pub minor: u32,
    pub mount_root: String,
    pub mount_point: String,
    pub fs_type: String,
    pub source: String,
}

fn unescape_mountinfo_field(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            if let Ok(code_str) = std::str::from_utf8(&bytes[i + 1..i + 4]) {
                if let Ok(val) = u8::from_str_radix(code_str, 8) {
                    out.push(val);
                    i += 4;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[must_use]
pub fn parse_mountinfo(content: &str) -> Vec<MountEntry> {
    let mut entries = Vec::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((left, right)) = line.split_once(" - ") else {
            continue;
        };
        let left_fields: Vec<&str> = left.split_whitespace().collect();
        let right_fields: Vec<&str> = right.split_whitespace().collect();
        if left_fields.len() < 5 || right_fields.len() < 2 {
            continue;
        }
        let Ok(mount_id) = left_fields[0].parse::<u64>() else {
            continue;
        };
        let Ok(parent_id) = left_fields[1].parse::<u64>() else {
            continue;
        };
        let Some((maj_s, min_s)) = left_fields[2].split_once(':') else {
            continue;
        };
        let (Ok(major), Ok(minor)) = (maj_s.parse::<u32>(), min_s.parse::<u32>()) else {
            continue;
        };

        entries.push(MountEntry {
            mount_id,
            parent_id,
            major,
            minor,
            mount_root: unescape_mountinfo_field(left_fields[3]),
            mount_point: unescape_mountinfo_field(left_fields[4]),
            fs_type: right_fields[0].to_string(),
            source: unescape_mountinfo_field(right_fields[1]),
        });
    }
    entries
}

#[must_use]
pub fn is_network_fs_type(fs_type: &str) -> bool {
    let lower = fs_type.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "nfs"
            | "nfs4"
            | "cifs"
            | "smb3"
            | "smbfs"
            | "fuse.sshfs"
            | "fuse.rclone"
            | "fuse.s3fs"
            | "davfs"
            | "9p"
            | "afs"
            | "ceph"
            | "glusterfs"
    )
}

#[must_use]
pub fn find_mount_for_path<'a>(entries: &'a [MountEntry], path: &Path) -> Option<&'a MountEntry> {
    let raw = path.to_string_lossy();
    let p = raw.as_ref();
    entries
        .iter()
        .filter(|entry| {
            let mp = entry.mount_point.as_str();
            if mp == "/" {
                p.starts_with('/')
            } else {
                p == mp
                    || (p.starts_with(mp)
                        && p.as_bytes().get(mp.len()).copied() == Some(b'/'))
            }
        })
        .max_by_key(|entry| entry.mount_point.len())
}

#[must_use]
pub fn block_device_from_mount_source(source: &str) -> Option<String> {
    let stripped = source.strip_prefix("/dev/")?;
    let name = stripped.rsplit('/').next()?;
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

#[must_use]
pub fn is_linux_virtual_fs(path: &Path, fs_type: Option<&str>) -> bool {
    if let Some(fst) = fs_type {
        let lower = fst.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "proc"
                | "sysfs"
                | "devtmpfs"
                | "tmpfs"
                | "devpts"
                | "cgroup"
                | "cgroup2"
                | "debugfs"
                | "tracefs"
                | "securityfs"
                | "pstore"
                | "efivarfs"
                | "fusectl"
                | "configfs"
                | "mqueue"
                | "hugetlbfs"
                | "autofs"
                | "binfmt_misc"
                | "bpf"
                | "nsfs"
                | "fuse"
                | "ramfs"
                | "rpc_pipefs"
        ) || lower.starts_with("fuse.")
        {
            return true;
        }
    }

    let raw = path.to_string_lossy();
    let norm: std::borrow::Cow<'_, str> = if raw.contains('\\') {
        std::borrow::Cow::Owned(raw.replace('\\', "/"))
    } else {
        raw
    };
    let bytes = norm.as_bytes();
    ["/proc", "/sys", "/dev", "/run"].iter().any(|prefix| {
        let p = prefix.as_bytes();
        bytes.starts_with(p) && (bytes.len() == p.len() || bytes.get(p.len()) == Some(&b'/'))
    })
}

#[must_use]
pub fn parse_sysfs_rotational(content: &str) -> DriveMediaType {
    match content.trim() {
        "0" => DriveMediaType::Ssd,
        "1" => DriveMediaType::Hdd,
        _ => DriveMediaType::Unknown,
    }
}

#[must_use]
pub fn strip_partition_suffix(dev: &str) -> String {
    if dev.starts_with("dm-") || dev.starts_with("md") {
        return dev.to_string();
    }
    if (dev.starts_with("nvme") || dev.starts_with("mmcblk")) && dev.contains('p') {
        if let Some((base, suffix)) = dev.rsplit_once('p') {
            if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) {
                return base.to_string();
            }
        }
    }
    let trimmed = dev.trim_end_matches(|c: char| c.is_ascii_digit());
    if trimmed.is_empty() {
        dev.to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn resolve_dm_slaves(device_name: &str, read_slaves: &dyn Fn(&str) -> Vec<String>) -> Vec<String> {
    let mut visited = HashSet::new();
    let mut physical = Vec::new();
    let mut stack = vec![device_name.to_string()];

    while let Some(dev) = stack.pop() {
        if !visited.insert(dev.clone()) {
            continue;
        }
        let slaves = read_slaves(&dev);
        if slaves.is_empty() {
            let parent = strip_partition_suffix(&dev);
            if !physical.contains(&parent) {
                physical.push(parent);
            }
        } else {
            for slave in slaves {
                stack.push(slave);
            }
        }
    }

    physical.sort();
    physical
}

#[must_use]
pub const fn blocks_to_allocated_bytes(st_blocks: u64) -> u64 {
    st_blocks.saturating_mul(512)
}

#[must_use]
pub const fn is_posix_special_mode(mode_type: u32) -> bool {
    matches!(mode_type, 0o010_000 | 0o020_000 | 0o060_000 | 0o140_000)
}

#[must_use]
pub const fn statvfs_block_unit(f_frsize: u64, f_bsize: u64) -> u64 {
    if f_frsize > 0 {
        f_frsize
    } else {
        f_bsize
    }
}

fn trim_trailing_posix_slash(raw: &str) -> &str {
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() && raw.starts_with('/') {
        "/"
    } else {
        trimmed
    }
}

fn is_strict_posix_subpath(root: &str, candidate: &str) -> bool {
    let r = trim_trailing_posix_slash(root);
    let c = trim_trailing_posix_slash(candidate);
    if r == c {
        return false;
    }
    if r == "/" {
        return c.starts_with('/') && c.len() > 1;
    }
    c.starts_with(r) && c.as_bytes().get(r.len()).copied() == Some(b'/')
}

#[must_use]
pub fn btrfs_effective_subvol_path(mount_point: &str, mount_root: &str, path: &Path) -> String {
    let mp = trim_trailing_posix_slash(mount_point);
    let mr = trim_trailing_posix_slash(mount_root);
    let raw = path.to_string_lossy();
    let p = trim_trailing_posix_slash(raw.as_ref());
    let rel = if mp == "/" {
        p.strip_prefix('/').unwrap_or("")
    } else if let Some(rest) = p.strip_prefix(mp) {
        rest.strip_prefix('/').unwrap_or("")
    } else {
        ""
    };
    if rel.is_empty() {
        if mr.is_empty() {
            "/".to_string()
        } else {
            mr.to_string()
        }
    } else if mr == "/" || mr.is_empty() {
        format!("/{rel}")
    } else {
        format!("{mr}/{rel}")
    }
}

#[must_use]
pub fn fs_internal_path_overlaps(a: &str, b: &str) -> bool {
    let a = trim_trailing_posix_slash(a);
    let b = trim_trailing_posix_slash(b);
    a == b || is_strict_posix_subpath(a, b) || is_strict_posix_subpath(b, a)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtrfsSameFsPlan {
    pub allowed_mount_points: HashSet<String>,
    pub blocked_mount_points: HashSet<String>,
}

#[must_use]
pub fn build_btrfs_same_fs_plan(
    entries: &[MountEntry],
    scan_root: &Path,
) -> Option<BtrfsSameFsPlan> {
    let root_mount = find_mount_for_path(entries, scan_root)?;
    if !root_mount.fs_type.eq_ignore_ascii_case("btrfs") {
        return None;
    }

    let root_str = scan_root.to_string_lossy();
    let root_norm = trim_trailing_posix_slash(root_str.as_ref());
    let root_internal =
        btrfs_effective_subvol_path(&root_mount.mount_point, &root_mount.mount_root, scan_root);

    let mut active_by_mount_point: HashMap<&str, &MountEntry> = HashMap::new();
    for entry in entries {
        let mp = trim_trailing_posix_slash(&entry.mount_point);
        active_by_mount_point.insert(mp, entry);
    }

    let mut same_btrfs_candidates: Vec<(String, String)> = Vec::new();
    let mut all_sub_mounts: Vec<String> = Vec::new();
    for (mp, entry) in active_by_mount_point {
        if !is_strict_posix_subpath(root_norm, mp) {
            continue;
        }
        all_sub_mounts.push(mp.to_string());
        if entry.fs_type.eq_ignore_ascii_case("btrfs") && entry.source == root_mount.source {
            let mr = trim_trailing_posix_slash(&entry.mount_root).to_string();
            same_btrfs_candidates.push((mp.to_string(), mr));
        }
    }

    same_btrfs_candidates.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then_with(|| a.0.cmp(&b.0)));

    let mut covered_internal = vec![root_internal];
    let mut allowed_mount_points = HashSet::new();
    for (mp, mr) in same_btrfs_candidates {
        if covered_internal
            .iter()
            .any(|existing| fs_internal_path_overlaps(existing, &mr))
        {
            continue;
        }
        covered_internal.push(mr);
        allowed_mount_points.insert(mp);
    }

    let mut blocked_mount_points = HashSet::new();
    for mp in all_sub_mounts {
        if !allowed_mount_points.contains(&mp) {
            blocked_mount_points.insert(mp);
        }
    }

    Some(BtrfsSameFsPlan {
        allowed_mount_points,
        blocked_mount_points,
    })
}

#[cfg(unix)]
mod imp {
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::ffi::CStr;
    use std::fs;
    use std::mem::MaybeUninit;
    use std::path::{Path, PathBuf};
    use std::sync::RwLock;

    use rayon::prelude::*;
    use rustix::fs::{open, statat, statvfs, AtFlags, FileType, Mode, OFlags, RawDir};
    use troy_model::{DriveMediaType, RawOsName};

    use super::{
        block_device_from_mount_source, blocks_to_allocated_bytes, build_btrfs_same_fs_plan,
        find_mount_for_path, is_linux_virtual_fs, is_network_fs_type, is_posix_special_mode,
        parse_mountinfo, parse_sysfs_rotational, resolve_dm_slaves, statvfs_block_unit,
        strip_partition_suffix, trim_trailing_posix_slash, BtrfsSameFsPlan, MountEntry,
    };
    use crate::traits::{
        CompactDirEntry, DeviceProbe, DirEntryMeta, DirListingBatch, DirReadOptions, FileIdentity,
        FsBackend, MetadataOrder, SameFsMatcher, ScanError, VolumeStats,
    };

    const BTRFS_SUPER_MAGIC: u32 = 0x9123_683E;

    const S_IFMT: u32 = 0o170_000;
    const S_IFDIR: u32 = 0o040_000;
    const S_IFLNK: u32 = 0o120_000;
    const GETDENTS_BUF_LEN: usize = 64 * 1024;
    type ChunkSink<'a> = dyn FnMut(DirListingBatch) -> Result<(), ScanError> + 'a;

    thread_local! {
        static RAW_DIR_BUF: RefCell<Vec<MaybeUninit<u8>>> =
            RefCell::new(vec![MaybeUninit::uninit(); GETDENTS_BUF_LEN]);
    }

    struct TlsBufGuard<'a> {
        cell: &'a RefCell<Vec<MaybeUninit<u8>>>,
        buf: Vec<MaybeUninit<u8>>,
    }

    impl<'a> TlsBufGuard<'a> {
        fn acquire(cell: &'a RefCell<Vec<MaybeUninit<u8>>>) -> Self {
            let mut buf = cell.take();
            if buf.len() < GETDENTS_BUF_LEN {
                buf.resize(GETDENTS_BUF_LEN, MaybeUninit::uninit());
            }
            Self { cell, buf }
        }
    }

    impl Drop for TlsBufGuard<'_> {
        fn drop(&mut self) {
            let buf = std::mem::take(&mut self.buf);
            if !buf.is_empty() {
                self.cell.replace(buf);
            }
        }
    }

    fn read_mountinfo_entries() -> Vec<MountEntry> {
        fs::read_to_string("/proc/self/mountinfo")
            .map(|content| parse_mountinfo(&content))
            .unwrap_or_default()
    }

    fn map_io_err(path: &Path, err: rustix::io::Errno) -> ScanError {
        if err == rustix::io::Errno::ACCESS || err == rustix::io::Errno::PERM {
            ScanError::AccessDenied {
                path: path.to_path_buf(),
            }
        } else if err == rustix::io::Errno::NOENT {
            ScanError::NotFound {
                path: path.to_path_buf(),
            }
        } else if err == rustix::io::Errno::NODEV || err == rustix::io::Errno::NXIO {
            ScanError::DeviceDisconnected {
                path: path.to_path_buf(),
                message: err.to_string(),
            }
        } else {
            ScanError::Io {
                path: path.to_path_buf(),
                message: err.to_string(),
            }
        }
    }

    fn push_unix_name(batch: &mut DirListingBatch, bytes: &[u8]) -> (u32, u16, bool) {
        match std::str::from_utf8(bytes) {
            Ok(valid) => {
                let (off, len) = batch.push_name(valid);
                (off, len, false)
            }
            Err(_) => {
                let lossy = String::from_utf8_lossy(bytes);
                let (off, len) = batch.push_name(&lossy);
                (off, len, true)
            }
        }
    }

    fn append_stat(
        dir_fd: &rustix::fd::OwnedFd,
        raw_name: &CStr,
        d_type: FileType,
        batch: &mut DirListingBatch,
    ) {
        let bytes = raw_name.to_bytes();

        let st = match statat(dir_fd, raw_name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) => st,
            Err(err) if err == rustix::io::Errno::ACCESS || err == rustix::io::Errno::PERM => {
                let entry_idx = batch.entries.len() as u32;
                let (name_offset, name_len, non_utf8) = push_unix_name(batch, bytes);
                if non_utf8 {
                    batch.record_raw_os_name(entry_idx, RawOsName::UnixBytes(bytes.to_vec()));
                }
                let is_dir = matches!(d_type, FileType::Directory);
                let is_symlink = matches!(d_type, FileType::Symlink);
                let is_special = matches!(
                    d_type,
                    FileType::Fifo
                        | FileType::Socket
                        | FileType::BlockDevice
                        | FileType::CharacterDevice
                );
                batch.entries.push(CompactDirEntry {
                    name_offset,
                    name_len,
                    is_dir,
                    is_symlink,
                    is_reparse_point: false,
                    is_cloud_only: false,
                    is_special,
                    io_error: false,
                    access_denied: true,
                    allocated_bytes: 0,
                    logical_bytes: 0,
                    file_id: None,
                    dev_id: None,
                    nlink: 1,
                });
                return;
            }
            Err(err) if err == rustix::io::Errno::NOENT => return,
            Err(_) => {
                let entry_idx = batch.entries.len() as u32;
                let (name_offset, name_len, non_utf8) = push_unix_name(batch, bytes);
                if non_utf8 {
                    batch.record_raw_os_name(entry_idx, RawOsName::UnixBytes(bytes.to_vec()));
                }
                batch.entries.push(CompactDirEntry {
                    name_offset,
                    name_len,
                    is_dir: matches!(d_type, FileType::Directory),
                    is_symlink: matches!(d_type, FileType::Symlink),
                    is_reparse_point: false,
                    is_cloud_only: false,
                    is_special: false,
                    io_error: true,
                    access_denied: false,
                    allocated_bytes: 0,
                    logical_bytes: 0,
                    file_id: None,
                    dev_id: None,
                    nlink: 1,
                });
                return;
            }
        };

        let mode_type = (st.st_mode as u32) & S_IFMT;
        let is_dir = mode_type == S_IFDIR;
        let is_symlink = mode_type == S_IFLNK;
        let is_special = is_posix_special_mode(mode_type);
        let logical = if is_special {
            0
        } else {
            st.st_size.max(0) as u64
        };
        let allocated = if is_symlink || is_special {
            0
        } else {
            blocks_to_allocated_bytes(st.st_blocks.max(0) as u64)
        };
        let dev = st.st_dev as u64;
        let ino = st.st_ino as u128;
        let entry_idx = batch.entries.len() as u32;
        let (name_offset, name_len, non_utf8) = push_unix_name(batch, bytes);
        if non_utf8 {
            batch.record_raw_os_name(entry_idx, RawOsName::UnixBytes(bytes.to_vec()));
        }

        batch.entries.push(CompactDirEntry {
            name_offset,
            name_len,
            is_dir,
            is_symlink,
            is_reparse_point: false,
            is_cloud_only: false,
            is_special,
            io_error: false,
            access_denied: false,
            allocated_bytes: allocated,
            logical_bytes: logical,
            file_id: (!is_special && ino != 0).then(|| FileIdentity::new(dev, ino)),
            dev_id: Some(dev),
            nlink: st.st_nlink as u32,
        });
    }

    #[derive(Debug, Default, Clone, Copy)]
    pub struct UnixFsBackend;

    impl UnixFsBackend {
        #[must_use]
        pub const fn new() -> Self {
            Self
        }

        fn list_directory(
            path: &Path,
            options: DirReadOptions,
            mut on_chunk: Option<&mut ChunkSink<'_>>,
        ) -> Result<DirListingBatch, ScanError> {
            const CHUNK: usize = 512;
            let dir_fd = open(
                path,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|e| map_io_err(path, e))?;

            RAW_DIR_BUF.with(|buf_cell| {
                let mut guard = TlsBufGuard::acquire(buf_cell);
                let mut batch = DirListingBatch::new();
                let mut raw_dir = RawDir::new(&dir_fd, guard.buf.as_mut_slice());
                let mut parallel = false;
                let mut names = Vec::new();
                let mut pending = Vec::new();
                loop {
                    let next = raw_dir
                        .next()
                        .transpose()
                        .map_err(|e| map_io_err(path, e))?;
                    if let Some(entry) = &next {
                        let name = entry.file_name();
                        if matches!(name.to_bytes(), b"." | b"..") {
                            continue;
                        }
                        let d_type = entry.file_type();
                        if options.order == MetadataOrder::Inode || parallel {
                            let start = names.len();
                            names.extend_from_slice(name.to_bytes_with_nul());
                            pending.push((entry.ino(), d_type, start..names.len()));
                            if pending.len() < if parallel { CHUNK * 4 } else { CHUNK } {
                                continue;
                            }
                        } else {
                            append_stat(&dir_fd, name, d_type, &mut batch);
                        }
                    }

                    if parallel && pending.len() > CHUNK {
                        let chunks: Vec<_> = pending
                            .par_chunks(CHUNK)
                            .map(|group| {
                                let mut part = DirListingBatch::with_capacity(group.len(), 0);
                                for (_, d_type, range) in group {
                                    if let Ok(name) = CStr::from_bytes_with_nul(&names[range.clone()]) {
                                        append_stat(&dir_fd, name, *d_type, &mut part);
                                    }
                                }
                                part
                            })
                            .collect();
                        if let Some(send) = on_chunk.as_mut() {
                            for part in chunks {
                                send(part)?;
                            }
                        }
                        pending.clear();
                        names.clear();
                    } else if !pending.is_empty() {
                        if options.order == MetadataOrder::Inode {
                            pending.sort_unstable_by_key(|(ino, _, _)| *ino);
                        }
                        for (_, d_type, range) in pending.drain(..) {
                            if let Ok(name) = CStr::from_bytes_with_nul(&names[range]) {
                                append_stat(&dir_fd, name, d_type, &mut batch);
                            }
                        }
                        names.clear();
                    }
                    if next.is_none() {
                        return Ok(batch);
                    }
                    if batch.entries.len() >= CHUNK {
                        if let Some(send) = &mut on_chunk {
                            send(std::mem::take(&mut batch))?;
                            parallel = options.parallel_stat;
                        }
                    }
                }
            })
        }
    }

    impl FsBackend for UnixFsBackend {
        fn read_dir(&self, path: &Path) -> Result<Vec<DirEntryMeta>, ScanError> {
            self.read_dir_batch(path)
                .map(|batch| batch.into_dir_entries(path))
        }

        fn read_dir_batch(&self, path: &Path) -> Result<DirListingBatch, ScanError> {
            Self::list_directory(path, DirReadOptions::default(), None)
        }

        fn read_options(&self, root: &DirEntryMeta, media: DriveMediaType) -> DirReadOptions {
            if media == DriveMediaType::Hdd
                && rustix::fs::statfs(&root.path).is_ok_and(|fs| fs.f_type == 0xef53)
            {
                DirReadOptions {
                    order: MetadataOrder::Inode,
                    ..DirReadOptions::default()
                }
            } else {
                DirReadOptions {
                    parallel_stat: media == DriveMediaType::Ssd,
                    is_network: media == DriveMediaType::Network,
                    ..DirReadOptions::default()
                }
            }
        }

        fn read_dir_chunked(
            &self,
            path: &Path,
            options: DirReadOptions,
            on_chunk: &mut ChunkSink<'_>,
        ) -> Result<DirListingBatch, ScanError> {
            Self::list_directory(path, options, Some(on_chunk))
        }

        fn stat_root(&self, path: &Path) -> Result<DirEntryMeta, ScanError> {
            let st = statat(rustix::fs::CWD, path, AtFlags::empty())
                .map_err(|e| map_io_err(path, e))?;
            let mode_type = (st.st_mode as u32) & S_IFMT;
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("/")
                .to_string();
            Ok(DirEntryMeta {
                name,
                path: path.to_path_buf(),
                is_dir: mode_type == S_IFDIR,
                is_symlink: mode_type == S_IFLNK,
                is_reparse_point: false,
                is_cloud_only: false,
                allocated_bytes: blocks_to_allocated_bytes(st.st_blocks.max(0) as u64),
                logical_bytes: st.st_size.max(0) as u64,
                file_id: Some(FileIdentity::new(st.st_dev as u64, st.st_ino as u128)),
                dev_id: Some(st.st_dev as u64),
                nlink: st.st_nlink as u32,
                access_denied: false,
            })
        }

        fn volume_stats(&self, path: &Path) -> Result<VolumeStats, ScanError> {
            let vfs = statvfs(path).map_err(|e| map_io_err(path, e))?;
            let unit = statvfs_block_unit(vfs.f_frsize as u64, vfs.f_bsize as u64);
            let total_bytes = (vfs.f_blocks as u64).saturating_mul(unit);
            let free_bytes = (vfs.f_bfree as u64).saturating_mul(unit);
            let used_bytes = total_bytes.saturating_sub(free_bytes);
            Ok(VolumeStats {
                total_bytes,
                free_bytes,
                used_bytes,
                purgeable_bytes: 0,
                other_volumes_bytes: 0,
            })
        }

        fn is_virtual_fs_path(&self, path: &Path) -> bool {
            let entries = read_mountinfo_entries();
            let fs_type = find_mount_for_path(&entries, path).map(|m| m.fs_type.as_str());
            if fs_type.is_some_and(is_network_fs_type) {
                return false;
            }
            is_linux_virtual_fs(path, fs_type)
        }

        fn may_have_virtual_children(&self, dir: &Path) -> bool {
            if dir == Path::new("/") || is_linux_virtual_fs(dir, None) {
                return true;
            }
            let dir_str = dir.to_string_lossy();
            let entries = read_mountinfo_entries();
            entries.iter().any(|m| {
                !is_network_fs_type(&m.fs_type)
                    && is_linux_virtual_fs(Path::new(&m.mount_point), Some(&m.fs_type))
                    && m.mount_point.starts_with(dir_str.as_ref())
            })
        }

        fn same_fs_matcher(
            &self,
            root_path: &Path,
            _root_dev_id: Option<u64>,
        ) -> Option<Box<dyn SameFsMatcher>> {
            let canon_root =
                fs::canonicalize(root_path).unwrap_or_else(|_| root_path.to_path_buf());
            let entries = read_mountinfo_entries();
            let plan = build_btrfs_same_fs_plan(&entries, &canon_root)?;
            let mut allowed_devs = HashSet::with_capacity(plan.allowed_mount_points.len());
            for mp in &plan.allowed_mount_points {
                if let Ok(st) = statat(rustix::fs::CWD, Path::new(mp), AtFlags::empty()) {
                    allowed_devs.insert(st.st_dev as u64);
                }
            }
            let root_fsid = statvfs(&canon_root)
                .ok()
                .map(|vfs| vfs.f_fsid)
                .filter(|&id| id != 0);
            Some(Box::new(BtrfsSameFsMatcher {
                plan,
                allowed_devs,
                dynamic_allowed_devs: RwLock::new(HashSet::new()),
                root_fsid,
                scan_root: root_path.to_path_buf(),
                canon_root,
            }))
        }
    }

    struct BtrfsSameFsMatcher {
        plan: BtrfsSameFsPlan,
        allowed_devs: HashSet<u64>,
        dynamic_allowed_devs: RwLock<HashSet<u64>>,
        root_fsid: Option<u64>,
        scan_root: PathBuf,
        canon_root: PathBuf,
    }

    impl SameFsMatcher for BtrfsSameFsMatcher {
        fn is_same_fs_dir(&self, child_path: &Path, entry_dev: u64) -> bool {
            let lookup_owned;
            let lookup_path = if self.canon_root != self.scan_root {
                if let Ok(rel) = child_path.strip_prefix(&self.scan_root) {
                    lookup_owned = self.canon_root.join(rel);
                    lookup_owned.as_path()
                } else {
                    child_path
                }
            } else {
                child_path
            };
            let raw = lookup_path.to_string_lossy();
            let norm = trim_trailing_posix_slash(raw.as_ref());
            if self.plan.blocked_mount_points.contains(norm) {
                return false;
            }
            if self.plan.allowed_mount_points.contains(norm)
                || self.allowed_devs.contains(&entry_dev)
            {
                return true;
            }
            if self
                .dynamic_allowed_devs
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&entry_dev)
            {
                return true;
            }
            let Some(root_fsid) = self.root_fsid else {
                return false;
            };
            let matched = rustix::fs::statfs(child_path)
                .is_ok_and(|fs| (fs.f_type as u32) == BTRFS_SUPER_MAGIC)
                && rustix::fs::statvfs(child_path).is_ok_and(|vfs| vfs.f_fsid == root_fsid);
            if matched {
                self.dynamic_allowed_devs
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(entry_dev);
            }
            matched
        }
    }

    #[derive(Debug, Default, Clone, Copy)]
    pub struct UnixDeviceProbe;

    impl UnixDeviceProbe {
        #[must_use]
        pub const fn new() -> Self {
            Self
        }

        fn block_name_for_path(path: &Path, mounts: &[MountEntry]) -> Option<String> {
            let st = statat(rustix::fs::CWD, path, AtFlags::empty()).ok()?;
            let major = rustix::fs::major(st.st_dev);
            let minor = rustix::fs::minor(st.st_dev);
            if major != 0 {
                let sys_link = format!("/sys/dev/block/{major}:{minor}");
                if let Ok(target) = fs::read_link(sys_link) {
                    if let Some(name) = target.file_name() {
                        return Some(name.to_string_lossy().into_owned());
                    }
                }
            }
            let mount = find_mount_for_path(mounts, path)?;
            if let Ok(canon) = fs::canonicalize(&mount.source) {
                if let Some(name) = canon.file_name() {
                    return Some(name.to_string_lossy().into_owned());
                }
            }
            block_device_from_mount_source(&mount.source)
        }

        fn physical_disks_for(path: &Path, mounts: &[MountEntry]) -> Vec<String> {
            let Some(dev) = Self::block_name_for_path(path, mounts) else {
                return Vec::new();
            };
            let base = strip_partition_suffix(&dev);
            resolve_dm_slaves(&base, &|name| {
                let slaves_dir = format!("/sys/block/{name}/slaves");
                fs::read_dir(slaves_dir)
                    .ok()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
        }
    }

    impl DeviceProbe for UnixDeviceProbe {
        fn probe_media_type(&self, path: &Path) -> DriveMediaType {
            let mounts = read_mountinfo_entries();
            if let Some(mount) = find_mount_for_path(&mounts, path) {
                if is_network_fs_type(&mount.fs_type) {
                    return DriveMediaType::Network;
                }
            }
            let disks = Self::physical_disks_for(path, &mounts);
            if disks.is_empty() {
                return DriveMediaType::Unknown;
            }
            let mut saw_ssd = false;
            for disk in disks {
                let rot_path = format!("/sys/block/{disk}/queue/rotational");
                if let Ok(content) = fs::read_to_string(rot_path) {
                    match parse_sysfs_rotational(&content) {
                        DriveMediaType::Hdd => return DriveMediaType::Hdd,
                        DriveMediaType::Ssd => saw_ssd = true,
                        _ => {}
                    }
                }
            }
            if saw_ssd {
                DriveMediaType::Ssd
            } else {
                DriveMediaType::Unknown
            }
        }

        fn physical_disk_id(&self, path: &Path) -> String {
            let mounts = read_mountinfo_entries();
            if let Some(mount) = find_mount_for_path(&mounts, path) {
                if is_network_fs_type(&mount.fs_type) {
                    return if mount.source.is_empty() {
                        mount.mount_point.clone()
                    } else {
                        mount.source.clone()
                    };
                }
            }
            let disks = Self::physical_disks_for(path, &mounts);
            if !disks.is_empty() {
                return disks.join("+");
            }
            if let Ok(st) = statat(rustix::fs::CWD, path, AtFlags::empty()) {
                let major = rustix::fs::major(st.st_dev);
                let minor = rustix::fs::minor(st.st_dev);
                return format!("dev-{major}:{minor}");
            }
            "unknown".to_string()
        }
    }
}

#[cfg(unix)]
pub use imp::{UnixDeviceProbe, UnixFsBackend};


