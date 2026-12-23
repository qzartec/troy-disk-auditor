//! Cross-platform file/folder owner lookup and parallel `ScanTree` owner indexing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use rayon::prelude::*;
use troy_model::{DriveMediaType, NodeId, ScanTree, OWNER_UNKNOWN};

/// Returns `true` when automatic post-scan owner indexing is safe and cheap for `media_type`.
///
/// For [`DriveMediaType::Network`] (SMB/NAS) and [`DriveMediaType::Cloud`], per-file ACL /
/// `GetNamedSecurityInfoW` round-trips can take minutes over WAN/VPN, so owner indexing is
/// deferred and opt-in only.
#[must_use]
pub const fn should_auto_index_owners(media_type: DriveMediaType) -> bool {
    !matches!(media_type, DriveMediaType::Network | DriveMediaType::Cloud)
}

/// Indexes owners for `tree` honoring media policy: for [`DriveMediaType::Network`] /
/// [`DriveMediaType::Cloud`], skips indexing (returning `None`) unless `explicit_opt_in` is `true`.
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

/// Queries the OS display name for the owner of `path`.
///
/// On Windows this resolves `DOMAIN\Account` (or `Account` / SID string) via
/// `GetNamedSecurityInfoW` + `LookupAccountSidW`. On Unix this returns `uid:<id>`.
#[must_use]
pub fn lookup_path_owner(path: &Path) -> String {
    let mut cache = HashMap::new();
    lookup_path_owner_cached(path, &mut cache)
}

/// Bulk-indexes owners for every non-removed leaf node in `tree` using parallel I/O
/// workers with SID-to-name caching.
///
/// Returns `(owners, node_owners)` ready for [`ScanTree::set_owner_table`].
/// If `cancel` is set to `true`, stops early and returns `None`.
#[must_use]
pub fn index_tree_owners(tree: &ScanTree, cancel: &AtomicBool) -> Option<(Vec<String>, Vec<u16>)> {
    let total_nodes = tree.len();
    if total_nodes == 0 {
        return Some((Vec::new(), Vec::new()));
    }

    // Collect (NodeId, PathBuf) for all non-removed leaf nodes iteratively (no recursion).
    let mut targets: Vec<(NodeId, PathBuf)> = Vec::new();
    let mut stack: Vec<(NodeId, PathBuf)> = vec![(NodeId::ROOT, tree.root_path.clone())];
    while let Some((id, path)) = stack.pop() {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let Some(node) = tree.node(id) else {
            continue;
        };
        if node.flags.is_removed() || node.flags.is_hidden_space() {
            continue;
        }
        if !node.flags.is_dir() {
            targets.push((id, path));
        } else {
            let mut has_child = false;
            for cid in tree.children(id) {
                has_child = true;
                let child_path = path.join(tree.name(cid));
                stack.push((cid, child_path));
            }
            if !has_child && node.allocated_bytes > 0 {
                targets.push((id, path));
            }
        }
    }

    if targets.is_empty() {
        return Some((Vec::new(), vec![OWNER_UNKNOWN; total_nodes]));
    }

    let owner_table: Mutex<(Vec<String>, HashMap<String, u16>)> =
        Mutex::new((Vec::new(), HashMap::new()));
    let sid_cache: Mutex<HashMap<Vec<u8>, String>> = Mutex::new(HashMap::new());

    // Process in parallel chunks so each worker maintains a thread-local SID cache
    // and only touches the shared mutex on cache misses.
    let results: Vec<(NodeId, u16)> = targets
        .par_chunks(256)
        .flat_map_iter(|chunk| {
            let mut local_sid_cache: HashMap<Vec<u8>, String> = HashMap::new();
            let mut local_owner_ids: HashMap<String, u16> = HashMap::new();
            let mut out = Vec::with_capacity(chunk.len());

            for (id, path) in chunk {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let owner_name =
                    lookup_path_owner_with_shared_cache(path, &mut local_sid_cache, &sid_cache);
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
                out.push((*id, owner_idx));
            }
            out
        })
        .collect();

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
fn lookup_path_owner_cached(path: &Path, local_cache: &mut HashMap<Vec<u8>, String>) -> String {
    let shared = Mutex::new(HashMap::new());
    lookup_path_owner_with_shared_cache(path, local_cache, &shared)
}

#[cfg(windows)]
fn lookup_path_owner_with_shared_cache(
    path: &Path,
    local_cache: &mut HashMap<Vec<u8>, String>,
    shared_cache: &Mutex<HashMap<Vec<u8>, String>>,
) -> String {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    const SE_FILE_OBJECT: u32 = 1;
    const OWNER_SECURITY_INFORMATION: u32 = 0x0000_0001;
    const ERROR_SUCCESS: u32 = 0;

    #[link(name = "advapi32")]
    extern "system" {
        fn GetNamedSecurityInfoW(
            p_object_name: *const u16,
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

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let mut owner_sid: *mut c_void = ptr::null_mut();
    let mut sd: *mut c_void = ptr::null_mut();

    let status = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner_sid,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut sd,
        )
    };

    if status != ERROR_SUCCESS || owner_sid.is_null() {
        if !sd.is_null() {
            unsafe { LocalFree(sd) };
        }
        return "Unknown".to_string();
    }

    let result = if unsafe { IsValidSid(owner_sid) } == 0 {
        "Unknown".to_string()
    } else {
        let sid_len = unsafe { GetLengthSid(owner_sid) } as usize;
        let sid_bytes = if sid_len > 0 && sid_len <= 128 {
            unsafe { std::slice::from_raw_parts(owner_sid.cast::<u8>(), sid_len) }.to_vec()
        } else {
            Vec::new()
        };

        if let Some(cached) = local_cache.get(&sid_bytes) {
            cached.clone()
        } else {
            let from_shared = shared_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&sid_bytes)
                .cloned();
            if let Some(cached) = from_shared {
                local_cache.insert(sid_bytes, cached.clone());
                cached
            } else {
                let mut name_buf = [0u16; 256];
                let mut name_len = name_buf.len() as u32;
                let mut domain_buf = [0u16; 256];
                let mut domain_len = domain_buf.len() as u32;
                let mut sid_use = 0u32;

                let ok = unsafe {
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

                let resolved = if ok != 0 && name_len > 0 {
                    let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
                    if domain_len > 0 {
                        let domain = String::from_utf16_lossy(&domain_buf[..domain_len as usize]);
                        format!("{domain}\\{name}")
                    } else {
                        name
                    }
                } else {
                    format_sid_fallback(&sid_bytes)
                };

                if !sid_bytes.is_empty() {
                    shared_cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(sid_bytes.clone(), resolved.clone());
                    local_cache.insert(sid_bytes, resolved.clone());
                }
                resolved
            }
        }
    };

    if !sd.is_null() {
        unsafe { LocalFree(sd) };
    }
    result
}

#[cfg(windows)]
fn format_sid_fallback(sid: &[u8]) -> String {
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
fn lookup_path_owner_cached(path: &Path, _local_cache: &mut HashMap<Vec<u8>, String>) -> String {
    let shared = Mutex::new(HashMap::new());
    lookup_path_owner_with_shared_cache(path, _local_cache, &shared)
}

#[cfg(not(windows))]
fn lookup_path_owner_with_shared_cache(
    path: &Path,
    _local_cache: &mut HashMap<Vec<u8>, String>,
    _shared_cache: &Mutex<HashMap<Vec<u8>, String>>,
) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            return format!("uid:{}", meta.uid());
        }
    }
    let _ = path;
    "Unknown".to_string()
}


