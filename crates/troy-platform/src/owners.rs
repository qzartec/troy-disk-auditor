use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use rayon::prelude::*;
use troy_model::{DriveMediaType, NodeId, ScanTree, OWNER_UNKNOWN};

const OWNER_INDEXER_THREADS: usize = 4;
const AD_DOMAIN_SLOW_FAILURE_MS: u64 = 500;

#[must_use]
pub const fn should_auto_index_owners(media_type: DriveMediaType) -> bool {
    !matches!(media_type, DriveMediaType::Network | DriveMediaType::Cloud)
}

#[must_use]
pub fn index_tree_owners_for_media(
    tree: &ScanTree,
    media_type: DriveMediaType,
    explicit_opt_in: bool,
    cancel: &AtomicBool,
) -> Option<(Vec<String>, Vec<u16>)> {
    if !explicit_opt_in && !should_auto_index_owners(media_type) {
        return None;
    }
    index_tree_owners(tree, cancel)
}

#[must_use]
pub fn lookup_path_owner(path: &Path) -> String {
    let resolver = SingleflightSidResolver::new();
    let mut local_cache = HashMap::new();
    lookup_path_owner_with_resolver(path, &mut local_cache, &resolver)
}

enum SidLookupSlot {
    InFlight(Arc<(Mutex<Option<String>>, Condvar)>),
    Resolved(String),
}

struct SingleflightSidResolver {
    slots: Mutex<HashMap<Vec<u8>, SidLookupSlot>>,
    unreachable_domains: Mutex<HashSet<Vec<u8>>>,
}

fn lock_unpoisoned<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl SingleflightSidResolver {
    fn new() -> Self {
        Self {
            slots: Mutex::new(HashMap::new()),
            unreachable_domains: Mutex::new(HashSet::new()),
        }
    }

    fn resolve_or_run<F>(&self, key: &[u8], domain_prefix: Option<&[u8]>, compute: F) -> String
    where
        F: FnOnce() -> (String, bool, Duration),
    {
        if let Some(prefix) = domain_prefix {
            if lock_unpoisoned(&self.unreachable_domains).contains(prefix) {
                return format_sid_fallback(key);
            }
        }

        let wait_pair = {
            let mut map = lock_unpoisoned(&self.slots);
            if let Some(slot) = map.get(key) {
                match slot {
                    SidLookupSlot::Resolved(name) => return name.clone(),
                    SidLookupSlot::InFlight(pair) => Some(Arc::clone(pair)),
                }
            } else {
                let pair = Arc::new((Mutex::new(None), Condvar::new()));
                map.insert(key.to_vec(), SidLookupSlot::InFlight(Arc::clone(&pair)));
                None
            }
        };

        if let Some(pair) = wait_pair {
            let (lock, cvar) = &*pair;
            let mut guard = lock_unpoisoned(lock);
            while guard.is_none() {
                guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
            }
            return guard.clone().unwrap_or_else(|| "Unknown".to_string());
        }

        let (resolved, succeeded, elapsed) = compute();
        if !succeeded && elapsed >= Duration::from_millis(AD_DOMAIN_SLOW_FAILURE_MS) {
            if let Some(prefix) = domain_prefix {
                lock_unpoisoned(&self.unreachable_domains).insert(prefix.to_vec());
            }
        }

        let notify_pair = {
            let mut map = lock_unpoisoned(&self.slots);
            let prev = map.insert(key.to_vec(), SidLookupSlot::Resolved(resolved.clone()));
            match prev {
                Some(SidLookupSlot::InFlight(pair)) => Some(pair),
                _ => None,
            }
        };

        if let Some(pair) = notify_pair {
            let (lock, cvar) = &*pair;
            let mut guard = lock_unpoisoned(lock);
            *guard = Some(resolved.clone());
            cvar.notify_all();
        }

        resolved
    }
}

#[must_use]
pub fn extract_domain_sid_prefix(sid: &[u8]) -> Option<&[u8]> {
    if sid.len() < 8 {
        return None;
    }
    let sub_count = sid[1] as usize;
    if sub_count < 5 {
        return None;
    }
    let first_sub = u32::from_le_bytes([sid[8], sid[9], sid[10], sid[11]]);
    if first_sub != 21 {
        return None;
    }
    let prefix_len = 8 + 4 * 4;
    if sid.len() >= prefix_len {
        Some(&sid[..prefix_len])
    } else {
        None
    }
}

fn reconstruct_node_path(tree: &ScanTree, id: NodeId, ancestors: &mut Vec<NodeId>, out: &mut PathBuf) {
    ancestors.clear();
    let mut cur = id;
    while cur != NodeId::ROOT {
        ancestors.push(cur);
        match tree.node(cur).and_then(|n| n.parent) {
            Some(parent) if parent != cur => cur = parent,
            _ => break,
        }
    }
    out.clear();
    out.push(&tree.root_path);
    for &nid in ancestors.iter().rev() {
        out.push(tree.name(nid));
    }
}

#[must_use]
pub fn index_tree_owners(tree: &ScanTree, cancel: &AtomicBool) -> Option<(Vec<String>, Vec<u16>)> {
    let total_nodes = tree.len();
    if total_nodes == 0 {
        return Some((Vec::new(), Vec::new()));
    }

    let mut targets: Vec<NodeId> = Vec::new();
    let mut stack: Vec<NodeId> = vec![NodeId::ROOT];
    while let Some(id) = stack.pop() {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let Some(node) = tree.node(id) else {
            continue;
        };
        if node.flags.is_removed() || node.flags.is_hidden_space() {
            continue;
        }
        targets.push(id);
        if node.flags.is_dir() {
            for cid in tree.children(id) {
                stack.push(cid);
            }
        }
    }

    if targets.is_empty() {
        return Some((Vec::new(), vec![OWNER_UNKNOWN; total_nodes]));
    }

    let owner_table: Mutex<(Vec<String>, HashMap<String, u16>)> =
        Mutex::new((Vec::new(), HashMap::new()));
    let resolver = SingleflightSidResolver::new();

    let run_work = || -> Vec<(NodeId, u16)> {
        targets
            .par_chunks(256)
            .flat_map_iter(|chunk| {
                let mut local_sid_cache: HashMap<Vec<u8>, String> = HashMap::new();
                let mut local_owner_ids: HashMap<String, u16> = HashMap::new();
                let mut ancestors: Vec<NodeId> = Vec::with_capacity(32);
                let mut path_buf = PathBuf::with_capacity(260);
                let mut out = Vec::with_capacity(chunk.len());

                for &id in chunk {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    reconstruct_node_path(tree, id, &mut ancestors, &mut path_buf);
                    let owner_name = lookup_path_owner_with_resolver(
                        &path_buf,
                        &mut local_sid_cache,
                        &resolver,
                    );
                    let owner_idx = if let Some(&existing) = local_owner_ids.get(&owner_name) {
                        existing
                    } else {
                        let mut guard = owner_table.lock().unwrap_or_else(|e| e.into_inner());
                        let idx = if let Some(&pos) = guard.1.get(&owner_name) {
                            pos
                        } else if guard.0.len() < usize::from(OWNER_UNKNOWN) {
                            let pos = guard.0.len() as u16;
                            guard.0.push(owner_name.clone());
                            guard.1.insert(owner_name.clone(), pos);
                            pos
                        } else {
                            OWNER_UNKNOWN
                        };
                        local_owner_ids.insert(owner_name, idx);
                        idx
                    };
                    out.push((id, owner_idx));
                }
                out
            })
            .collect()
    };

    let results = match rayon::ThreadPoolBuilder::new()
        .num_threads(OWNER_INDEXER_THREADS)
        .thread_name(|idx| format!("troy-owner-{idx}"))
        .build()
    {
        Ok(pool) => pool.install(run_work),
        Err(_) => run_work(),
    };

    if cancel.load(Ordering::Acquire) {
        return None;
    }

    let mut node_owners = vec![OWNER_UNKNOWN; total_nodes];
    for (id, owner_idx) in results {
        if let Some(slot) = node_owners.get_mut(id.index()) {
            *slot = owner_idx;
        }
    }

    let owners = owner_table
        .into_inner()
        .unwrap_or_else(|e| e.into_inner())
        .0;
    Some((owners, node_owners))
}

#[cfg(windows)]
fn lookup_path_owner_with_resolver(
    path: &Path,
    local_cache: &mut HashMap<Vec<u8>, String>,
    resolver: &SingleflightSidResolver,
) -> String {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_INSUFFICIENT_BUFFER, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };

    const SE_FILE_OBJECT: u32 = 1;
    const OWNER_SECURITY_INFORMATION: u32 = 0x0000_0001;
    const READ_CONTROL: u32 = 0x0002_0000;
    const ERROR_SUCCESS: u32 = 0;

    #[link(name = "advapi32")]
    extern "system" {
        fn GetSecurityInfo(
            handle: HANDLE,
            object_type: u32,
            security_info: u32,
            ppsid_owner: *mut *mut c_void,
            ppsid_group: *mut *mut c_void,
            pp_dacl: *mut *mut c_void,
            pp_sacl: *mut *mut c_void,
            pp_security_descriptor: *mut *mut c_void,
        ) -> u32;

        fn GetLengthSid(psid: *const c_void) -> u32;
        fn IsValidSid(psid: *const c_void) -> i32;

        fn LookupAccountSidW(
            lp_system_name: *const u16,
            lp_sid: *const c_void,
            lp_name: *mut u16,
            cch_name: *mut u32,
            lp_referenced_domain_name: *mut u16,
            cch_referenced_domain_name: *mut u32,
            pe_use: *mut u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(hmem: *mut c_void) -> *mut c_void;
    }

    struct LocalAllocGuard(*mut c_void);
    impl Drop for LocalAllocGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { LocalFree(self.0) };
            }
        }
    }

    struct WinHandleGuard(HANDLE);
    impl Drop for WinHandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    let ext_path = crate::atomic_tx::to_extended_windows_path(path);
    let wide: Vec<u16> = ext_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let raw_handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    if raw_handle == INVALID_HANDLE_VALUE || raw_handle.is_null() {
        return "Unknown".to_string();
    }
    let handle_guard = WinHandleGuard(raw_handle);

    let mut owner_sid: *mut c_void = ptr::null_mut();
    let mut sd: *mut c_void = ptr::null_mut();

    let status = unsafe {
        GetSecurityInfo(
            handle_guard.0,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner_sid,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut sd,
        )
    };
    let _sd_guard = LocalAllocGuard(sd);

    if status != ERROR_SUCCESS || owner_sid.is_null() || unsafe { IsValidSid(owner_sid) } == 0 {
        return "Unknown".to_string();
    }

    let sid_len = unsafe { GetLengthSid(owner_sid) } as usize;
    if sid_len == 0 || sid_len > 128 {
        return "Unknown".to_string();
    }
    let sid_bytes = unsafe { std::slice::from_raw_parts(owner_sid.cast::<u8>(), sid_len) }.to_vec();

    if let Some(cached) = local_cache.get(&sid_bytes) {
        return cached.clone();
    }

    let domain_prefix = extract_domain_sid_prefix(&sid_bytes);
    let resolved = resolver.resolve_or_run(&sid_bytes, domain_prefix, || {
        let started = Instant::now();
        let mut name_buf = vec![0u16; 256];
        let mut name_len = name_buf.len() as u32;
        let mut domain_buf = vec![0u16; 256];
        let mut domain_len = domain_buf.len() as u32;
        let mut sid_use = 0u32;

        let mut ok = 0i32;
        for attempt in 0..2 {
            ok = unsafe {
                LookupAccountSidW(
                    ptr::null(),
                    owner_sid,
                    name_buf.as_mut_ptr(),
                    &mut name_len,
                    domain_buf.as_mut_ptr(),
                    &mut domain_len,
                    &mut sid_use,
                )
            };
            if ok != 0 || attempt == 1 || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
                break;
            }
            name_buf.resize(name_len as usize + 1, 0);
            domain_buf.resize(domain_len as usize + 1, 0);
        }

        let elapsed = started.elapsed();
        if ok != 0 && name_len > 0 {
            let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let formatted = if domain_len > 0 {
                let domain = String::from_utf16_lossy(&domain_buf[..domain_len as usize]);
                format!("{domain}\\{name}")
            } else {
                name
            };
            (formatted, true, elapsed)
        } else {
            (format_sid_fallback(&sid_bytes), false, elapsed)
        }
    });

    local_cache.insert(sid_bytes, resolved.clone());
    resolved
}

#[must_use]
pub fn format_sid_fallback(sid: &[u8]) -> String {
    if sid.len() < 8 {
        return "Unknown".to_string();
    }
    let rev = sid[0];
    let sub_count = sid[1] as usize;
    let auth = ((sid[2] as u64) << 40)
        | ((sid[3] as u64) << 32)
        | ((sid[4] as u64) << 24)
        | ((sid[5] as u64) << 16)
        | ((sid[6] as u64) << 8)
        | (sid[7] as u64);
    let mut s = format!("S-{rev}-{auth}");
    for i in 0..sub_count {
        let off = 8 + i * 4;
        if off + 4 <= sid.len() {
            let sub = u32::from_le_bytes([sid[off], sid[off + 1], sid[off + 2], sid[off + 3]]);
            s.push('-');
            s.push_str(&sub.to_string());
        }
    }
    s
}

#[cfg(not(windows))]
fn lookup_path_owner_with_resolver(
    path: &Path,
    local_cache: &mut HashMap<Vec<u8>, String>,
    resolver: &SingleflightSidResolver,
) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            let uid = meta.uid();
            let key = uid.to_le_bytes().to_vec();
            if let Some(cached) = local_cache.get(&key) {
                return cached.clone();
            }
            let resolved = resolver.resolve_or_run(&key, None, || {
                let name = lookup_unix_uid_name(uid).unwrap_or_else(|| format!("uid:{uid}"));
                (name, true, Duration::ZERO)
            });
            local_cache.insert(key, resolved.clone());
            return resolved;
        }
    }
    let _ = (path, local_cache, resolver);
    "Unknown".to_string()
}

#[cfg(unix)]
fn lookup_unix_uid_name(uid: u32) -> Option<String> {
    use std::ffi::{c_char, c_int, CStr};
    use std::ptr;

    #[repr(C)]
    struct Passwd {
        pw_name: *mut c_char,
        pw_passwd: *mut c_char,
        pw_uid: u32,
        pw_gid: u32,
        pw_gecos: *mut c_char,
        pw_dir: *mut c_char,
        pw_shell: *mut c_char,
    }

    extern "C" {
        fn getpwuid_r(
            uid: u32,
            pwd: *mut Passwd,
            buf: *mut c_char,
            buflen: usize,
            result: *mut *mut Passwd,
        ) -> c_int;
    }

    let mut pwd = Passwd {
        pw_name: ptr::null_mut(),
        pw_passwd: ptr::null_mut(),
        pw_uid: 0,
        pw_gid: 0,
        pw_gecos: ptr::null_mut(),
        pw_dir: ptr::null_mut(),
        pw_shell: ptr::null_mut(),
    };
    let mut buf = vec![0u8; 4096];
    let mut result: *mut Passwd = ptr::null_mut();
    let rc = unsafe {
        getpwuid_r(
            uid,
            &mut pwd,
            buf.as_mut_ptr().cast::<c_char>(),
            buf.len(),
            &mut result,
        )
    };
    if rc == 0 && !result.is_null() && !pwd.pw_name.is_null() {
        let cstr = unsafe { CStr::from_ptr(pwd.pw_name) };
        let name = cstr.to_string_lossy().into_owned();
        if !name.is_empty() {
            return Some(name);
        }
    }
    None
}


