//! Concrete cloud storage provider implementations (Google Drive, Dropbox,
//! OneDrive, Box) and conversion from [`CloudEntry`] lists into [`ScanTree`].

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use troy_model::{NodeFlags, NodeId, ScanTree, SourceKind};

use crate::oauth::push_percent_encoded;
use crate::retry::parse_retry_after;
use crate::traits::{
    CloudAccount, CloudEntry, CloudError, CloudHttpClient, CloudProvider, CloudProviderKind,
    CloudQuota, HttpResponse,
};

const DEFAULT_RETRY_AFTER_SECS: u64 = 1;

fn map_http_status(resp: HttpResponse) -> Result<String, CloudError> {
    match resp.status {
        200..=299 => Ok(resp.body),
        401 => Err(CloudError::Unauthorized),
        404 => Err(CloudError::NotFound),
        429 => Err(CloudError::RateLimited {
            retry_after_secs: parse_retry_after(&resp.headers).unwrap_or(DEFAULT_RETRY_AFTER_SECS),
        }),
        status => Err(CloudError::Api {
            status,
            message: resp.body,
        }),
    }
}

fn parse_json<T: for<'de> Deserialize<'de>>(body: &str, context: &str) -> Result<T, CloudError> {
    serde_json::from_str(body)
        .map_err(|e| CloudError::Parse(format!("{context}: {e}")))
}

fn parse_u64_field(value: &Option<serde_json::Value>) -> u64 {
    match value {
        Some(serde_json::Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(serde_json::Value::String(s)) => s.parse::<u64>().unwrap_or(0),
        _ => 0,
    }
}

/// Converts a flat list of [`CloudEntry`] items into a [`ScanTree`] tagged with
/// [`SourceKind::CloudRemote`], properly nesting directories, attaching orphaned
/// entries to [`NodeId::ROOT`], and calling [`ScanTree::recompute_aggregates`].
#[must_use]
pub fn entries_to_scan_tree(
    account: &CloudAccount,
    quota: &CloudQuota,
    entries: &[CloudEntry],
) -> ScanTree {
    let root_label = format!("cloud://{}/{}", account.provider.display_name(), account.id);
    let mut tree = ScanTree::new(root_label, SourceKind::CloudRemote);
    tree.volume_total_bytes = quota.total_bytes;
    tree.volume_used_bytes = quota.used_bytes;

    if entries.is_empty() {
        return tree;
    }

    let id_to_index: HashMap<&str, usize> = entries
        .iter()
        .enumerate()
        .map(|(idx, e)| (e.id.as_str(), idx))
        .collect();

    let mut dir_nodes: HashMap<&str, NodeId> = HashMap::new();
    let mut visiting: HashSet<&str> = HashSet::new();

    // Create directory nodes recursively (with cycle guard), returning their NodeId.
    fn ensure_dir<'a>(
        idx: usize,
        entries: &'a [CloudEntry],
        id_to_index: &HashMap<&'a str, usize>,
        dir_nodes: &mut HashMap<&'a str, NodeId>,
        visiting: &mut HashSet<&'a str>,
        tree: &mut ScanTree,
    ) -> NodeId {
        let entry = &entries[idx];
        if let Some(&existing) = dir_nodes.get(entry.id.as_str()) {
            return existing;
        }
        if !visiting.insert(entry.id.as_str()) {
            return NodeId::ROOT;
        }

        let parent_node = match entry.parent_id.as_deref() {
            Some(pid) if pid != "root" && pid != "0" => match id_to_index.get(pid) {
                Some(&pidx) if entries[pidx].is_dir => {
                    ensure_dir(pidx, entries, id_to_index, dir_nodes, visiting, tree)
                }
                _ => NodeId::ROOT,
            },
            _ => NodeId::ROOT,
        };

        let mut flags = NodeFlags::DIR;
        flags.insert(NodeFlags::CLOUD_ONLY);
        let node_id = tree
            .add_child(parent_node, &entry.name, flags, 0, 0)
            .unwrap_or(NodeId::ROOT);
        visiting.remove(entry.id.as_str());
        dir_nodes.insert(entry.id.as_str(), node_id);
        node_id
    }

    // First pass: materialize all directories.
    for (idx, entry) in entries.iter().enumerate() {
        if entry.is_dir {
            ensure_dir(
                idx,
                entries,
                &id_to_index,
                &mut dir_nodes,
                &mut visiting,
                &mut tree,
            );
        }
    }

    // Second pass: attach all files to their parent directory (or root if orphaned).
    for entry in entries {
        if entry.is_dir {
            continue;
        }
        let parent_node = entry
            .parent_id
            .as_deref()
            .and_then(|pid| dir_nodes.get(pid).copied())
            .unwrap_or(NodeId::ROOT);
        let mut flags = NodeFlags::FILE;
        flags.insert(NodeFlags::CLOUD_ONLY);
        let _ = tree.add_child(
            parent_node,
            &entry.name,
            flags,
            entry.size_bytes,
            entry.size_bytes,
        );
    }

    tree.recompute_aggregates();
    tree
}

// ============================================================================
// Google Drive (v3)
// ============================================================================

/// Google Drive REST API v3 provider.
pub struct GoogleDriveProvider<C: CloudHttpClient> {
    client: C,
    access_token: String,
    base_url: String,
}

impl<C: CloudHttpClient> GoogleDriveProvider<C> {
    pub const DEFAULT_BASE_URL: &'static str = "https://www.googleapis.com";

    /// Creates a provider targeting the default Google Drive API base URL.
    #[must_use]
    pub fn new(client: C, access_token: impl Into<String>) -> Self {
        Self {
            client,
            access_token: access_token.into(),
            base_url: Self::DEFAULT_BASE_URL.to_string(),
        }
    }

    fn auth_header(&self) -> String {
        format!("Bearer {}", self.access_token)
    }
}

#[derive(Deserialize)]
struct GDriveAboutResp {
    #[serde(rename = "storageQuota")]
    storage_quota: GDriveQuota,
}

#[derive(Deserialize)]
struct GDriveQuota {
    limit: Option<serde_json::Value>,
    usage: Option<serde_json::Value>,
    #[serde(rename = "usageInDriveTrash")]
    usage_in_drive_trash: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct GDriveFileListResp {
    #[serde(rename = "nextPageToken")]
    next_page_token: Option<String>,
    #[serde(default)]
    files: Vec<GDriveFile>,
}

#[derive(Deserialize)]
struct GDriveFile {
    id: String,
    name: String,
    #[serde(rename = "mimeType")]
    mime_type: String,
    size: Option<serde_json::Value>,
    #[serde(default)]
    parents: Vec<String>,
    #[serde(rename = "modifiedTime")]
    modified_time: Option<String>,
}

impl<C: CloudHttpClient> CloudProvider for GoogleDriveProvider<C> {
    fn kind(&self) -> CloudProviderKind {
        CloudProviderKind::GoogleDrive
    }

    fn fetch_quota(&self) -> Result<CloudQuota, CloudError> {
        let url = format!("{}/drive/v3/about?fields=storageQuota", self.base_url);
        let auth = self.auth_header();
        let resp = self.client.get(&url, &[("Authorization", &auth)])?;
        let body = map_http_status(resp)?;
        let parsed: GDriveAboutResp = parse_json(&body, "google drive about")?;
        Ok(CloudQuota {
            total_bytes: parse_u64_field(&parsed.storage_quota.limit),
            used_bytes: parse_u64_field(&parsed.storage_quota.usage),
            trash_bytes: parse_u64_field(&parsed.storage_quota.usage_in_drive_trash),
        })
    }

    fn list_all_entries(&self) -> Result<Vec<CloudEntry>, CloudError> {
        let auth = self.auth_header();
        let mut entries = Vec::new();
        let mut page_token: Option<String> = None;

        loop {
            let mut url = format!(
                "{}/drive/v3/files?pageSize=1000&fields=nextPageToken,files(id,name,mimeType,size,parents,modifiedTime)",
                self.base_url
            );
            if let Some(ref token) = page_token {
                url.push_str("&pageToken=");
                push_percent_encoded(&mut url, token);
            }
            let resp = self.client.get(&url, &[("Authorization", &auth)])?;
            let body = map_http_status(resp)?;
            let parsed: GDriveFileListResp = parse_json(&body, "google drive files")?;
            for f in parsed.files {
                let is_dir = f.mime_type == "application/vnd.google-apps.folder";
                entries.push(CloudEntry {
                    id: f.id,
                    parent_id: f.parents.into_iter().next(),
                    name: f.name,
                    is_dir,
                    size_bytes: if is_dir { 0 } else { parse_u64_field(&f.size) },
                    modified_rfc3339: f.modified_time,
                });
            }
            match parsed.next_page_token {
                Some(t) if !t.is_empty() => page_token = Some(t),
                _ => break,
            }
        }

        Ok(entries)
    }

    fn delete_entry(&self, entry_id: &str, _is_dir: bool) -> Result<(), CloudError> {
        let url = format!("{}/drive/v3/files/{entry_id}", self.base_url);
        let auth = self.auth_header();
        let resp = self.client.delete(&url, &[("Authorization", &auth)])?;
        map_http_status(resp)?;
        Ok(())
    }
}

// ============================================================================
// Dropbox (v2)
// ============================================================================

/// Dropbox HTTP API v2 provider.
pub struct DropboxProvider<C: CloudHttpClient> {
    client: C,
    access_token: String,
    base_url: String,
}

impl<C: CloudHttpClient> DropboxProvider<C> {
    pub const DEFAULT_BASE_URL: &'static str = "https://api.dropboxapi.com";

    /// Creates a provider targeting the default Dropbox API base URL.
    #[must_use]
    pub fn new(client: C, access_token: impl Into<String>) -> Self {
        Self {
            client,
            access_token: access_token.into(),
            base_url: Self::DEFAULT_BASE_URL.to_string(),
        }
    }

    fn auth_header(&self) -> String {
        format!("Bearer {}", self.access_token)
    }
}

#[derive(Deserialize)]
struct DropboxSpaceUsage {
    used: u64,
    allocation: DropboxAllocation,
}

#[derive(Deserialize)]
struct DropboxAllocation {
    allocated: Option<u64>,
}

#[derive(Deserialize)]
struct DropboxListFolderResp {
    entries: Vec<DropboxEntry>,
    cursor: String,
    has_more: bool,
}

#[derive(Deserialize)]
struct DropboxEntry {
    #[serde(rename = ".tag")]
    tag: String,
    id: Option<String>,
    name: String,
    path_lower: String,
    #[serde(default)]
    size: u64,
    server_modified: Option<String>,
}

fn dropbox_parent_path(path_lower: &str) -> Option<String> {
    let trimmed = path_lower.trim_end_matches('/');
    let idx = trimmed.rfind('/')?;
    if idx == 0 {
        None
    } else {
        Some(trimmed[..idx].to_string())
    }
}

impl<C: CloudHttpClient> CloudProvider for DropboxProvider<C> {
    fn kind(&self) -> CloudProviderKind {
        CloudProviderKind::Dropbox
    }

    fn fetch_quota(&self) -> Result<CloudQuota, CloudError> {
        let url = format!("{}/2/users/get_space_usage", self.base_url);
        let auth = self.auth_header();
        let resp = self
            .client
            .post_json(&url, &[("Authorization", &auth)], "null")?;
        let body = map_http_status(resp)?;
        let parsed: DropboxSpaceUsage = parse_json(&body, "dropbox space usage")?;
        Ok(CloudQuota {
            total_bytes: parsed.allocation.allocated.unwrap_or(0),
            used_bytes: parsed.used,
            trash_bytes: 0,
        })
    }

    fn list_all_entries(&self) -> Result<Vec<CloudEntry>, CloudError> {
        let auth = self.auth_header();
        let mut entries = Vec::new();

        let first_url = format!("{}/2/files/list_folder", self.base_url);
        let resp = self.client.post_json(
            &first_url,
            &[("Authorization", &auth)],
            r#"{"path":"","recursive":true}"#,
        )?;
        let body = map_http_status(resp)?;
        let mut page: DropboxListFolderResp = parse_json(&body, "dropbox list_folder")?;

        loop {
            for e in page.entries {
                let is_dir = e.tag == "folder";
                let id = e.path_lower.clone();
                let parent_id = dropbox_parent_path(&e.path_lower);
                let _ = e.id;
                entries.push(CloudEntry {
                    id,
                    parent_id,
                    name: e.name,
                    is_dir,
                    size_bytes: if is_dir { 0 } else { e.size },
                    modified_rfc3339: e.server_modified,
                });
            }
            if !page.has_more {
                break;
            }
            let cont_url = format!("{}/2/files/list_folder/continue", self.base_url);
            let cont_body = serde_json::json!({ "cursor": page.cursor }).to_string();
            let resp = self
                .client
                .post_json(&cont_url, &[("Authorization", &auth)], &cont_body)?;
            let body = map_http_status(resp)?;
            page = parse_json(&body, "dropbox list_folder/continue")?;
        }

        Ok(entries)
    }

    fn delete_entry(&self, entry_id: &str, _is_dir: bool) -> Result<(), CloudError> {
        let url = format!("{}/2/files/delete_v2", self.base_url);
        let auth = self.auth_header();
        let payload = serde_json::json!({ "path": entry_id }).to_string();
        let resp = self
            .client
            .post_json(&url, &[("Authorization", &auth)], &payload)?;
        map_http_status(resp)?;
        Ok(())
    }
}

// ============================================================================
// OneDrive (Microsoft Graph v1.0)
// ============================================================================

/// Microsoft OneDrive (Graph API v1.0) provider.
pub struct OneDriveProvider<C: CloudHttpClient> {
    client: C,
    access_token: String,
    base_url: String,
}

impl<C: CloudHttpClient> OneDriveProvider<C> {
    pub const DEFAULT_BASE_URL: &'static str = "https://graph.microsoft.com";

    /// Creates a provider targeting the default Microsoft Graph API base URL.
    #[must_use]
    pub fn new(client: C, access_token: impl Into<String>) -> Self {
        Self {
            client,
            access_token: access_token.into(),
            base_url: Self::DEFAULT_BASE_URL.to_string(),
        }
    }

    fn auth_header(&self) -> String {
        format!("Bearer {}", self.access_token)
    }
}

#[derive(Deserialize)]
struct OneDriveInfo {
    quota: OneDriveQuota,
}

#[derive(Deserialize)]
struct OneDriveQuota {
    total: u64,
    used: u64,
    #[serde(default)]
    deleted: u64,
}

#[derive(Deserialize)]
struct OneDriveListResp {
    #[serde(default)]
    value: Vec<OneDriveItem>,
    #[serde(rename = "@odata.nextLink")]
    next_link: Option<String>,
}

#[derive(Deserialize)]
struct OneDriveItem {
    id: String,
    name: String,
    #[serde(default)]
    size: u64,
    folder: Option<serde_json::Value>,
    #[serde(rename = "parentReference")]
    parent_reference: Option<OneDriveParentRef>,
    #[serde(rename = "lastModifiedDateTime")]
    last_modified: Option<String>,
}

#[derive(Deserialize)]
struct OneDriveParentRef {
    id: Option<String>,
}

impl<C: CloudHttpClient> CloudProvider for OneDriveProvider<C> {
    fn kind(&self) -> CloudProviderKind {
        CloudProviderKind::OneDrive
    }

    fn fetch_quota(&self) -> Result<CloudQuota, CloudError> {
        let url = format!("{}/v1.0/me/drive", self.base_url);
        let auth = self.auth_header();
        let resp = self.client.get(&url, &[("Authorization", &auth)])?;
        let body = map_http_status(resp)?;
        let parsed: OneDriveInfo = parse_json(&body, "onedrive quota")?;
        Ok(CloudQuota {
            total_bytes: parsed.quota.total,
            used_bytes: parsed.quota.used,
            trash_bytes: parsed.quota.deleted,
        })
    }

    fn list_all_entries(&self) -> Result<Vec<CloudEntry>, CloudError> {
        let auth = self.auth_header();
        let mut entries = Vec::new();
        let mut next_url = Some(format!("{}/v1.0/me/drive/root/children", self.base_url));

        while let Some(url) = next_url {
            let resp = self.client.get(&url, &[("Authorization", &auth)])?;
            let body = map_http_status(resp)?;
            let parsed: OneDriveListResp = parse_json(&body, "onedrive children")?;
            for item in parsed.value {
                let is_dir = item.folder.is_some();
                let parent_id = item.parent_reference.and_then(|p| p.id);
                entries.push(CloudEntry {
                    id: item.id,
                    parent_id,
                    name: item.name,
                    is_dir,
                    size_bytes: if is_dir { 0 } else { item.size },
                    modified_rfc3339: item.last_modified,
                });
            }
            next_url = parsed.next_link.filter(|s| !s.is_empty());
        }

        Ok(entries)
    }

    fn delete_entry(&self, entry_id: &str, _is_dir: bool) -> Result<(), CloudError> {
        let url = format!("{}/v1.0/me/drive/items/{entry_id}", self.base_url);
        let auth = self.auth_header();
        let resp = self.client.delete(&url, &[("Authorization", &auth)])?;
        map_http_status(resp)?;
        Ok(())
    }
}

// ============================================================================
// Box (v2.0)
// ============================================================================

/// Box REST API v2.0 provider.
pub struct BoxProvider<C: CloudHttpClient> {
    client: C,
    access_token: String,
    base_url: String,
}

impl<C: CloudHttpClient> BoxProvider<C> {
    pub const DEFAULT_BASE_URL: &'static str = "https://api.box.com";

    /// Creates a provider targeting the default Box API base URL.
    #[must_use]
    pub fn new(client: C, access_token: impl Into<String>) -> Self {
        Self {
            client,
            access_token: access_token.into(),
            base_url: Self::DEFAULT_BASE_URL.to_string(),
        }
    }

    fn auth_header(&self) -> String {
        format!("Bearer {}", self.access_token)
    }
}

#[derive(Deserialize)]
struct BoxUserResp {
    space_amount: u64,
    space_used: u64,
}

#[derive(Deserialize)]
struct BoxItemsResp {
    total_count: usize,
    offset: usize,
    entries: Vec<BoxItem>,
}

#[derive(Deserialize)]
struct BoxItem {
    #[serde(rename = "type")]
    item_type: String,
    id: String,
    name: String,
    #[serde(default)]
    size: u64,
    modified_at: Option<String>,
}

impl<C: CloudHttpClient> CloudProvider for BoxProvider<C> {
    fn kind(&self) -> CloudProviderKind {
        CloudProviderKind::Box
    }

    fn fetch_quota(&self) -> Result<CloudQuota, CloudError> {
        let url = format!("{}/2.0/users/me", self.base_url);
        let auth = self.auth_header();
        let resp = self.client.get(&url, &[("Authorization", &auth)])?;
        let body = map_http_status(resp)?;
        let parsed: BoxUserResp = parse_json(&body, "box user quota")?;
        Ok(CloudQuota {
            total_bytes: parsed.space_amount,
            used_bytes: parsed.space_used,
            trash_bytes: 0,
        })
    }

    fn list_all_entries(&self) -> Result<Vec<CloudEntry>, CloudError> {
        let auth = self.auth_header();
        let mut entries = Vec::new();
        let mut folders_to_visit = vec!["0".to_string()];

        while let Some(folder_id) = folders_to_visit.pop() {
            let mut offset = 0usize;
            loop {
                let url = format!(
                    "{}/2.0/folders/{folder_id}/items?limit=100&offset={offset}",
                    self.base_url
                );
                let resp = self.client.get(&url, &[("Authorization", &auth)])?;
                let body = map_http_status(resp)?;
                let parsed: BoxItemsResp = parse_json(&body, "box folder items")?;
                let page_count = parsed.entries.len();

                for item in parsed.entries {
                    let is_dir = item.item_type == "folder";
                    if is_dir {
                        folders_to_visit.push(item.id.clone());
                    }
                    entries.push(CloudEntry {
                        id: item.id,
                        parent_id: Some(folder_id.clone()),
                        name: item.name,
                        is_dir,
                        size_bytes: if is_dir { 0 } else { item.size },
                        modified_rfc3339: item.modified_at,
                    });
                }

                let next_offset = parsed.offset + page_count;
                if page_count == 0 || next_offset >= parsed.total_count {
                    break;
                }
                offset = next_offset;
            }
        }

        Ok(entries)
    }

    fn delete_entry(&self, entry_id: &str, is_dir: bool) -> Result<(), CloudError> {
        let resource = if is_dir { "folders" } else { "files" };
        let url = format!("{}/2.0/{resource}/{entry_id}", self.base_url);
        let auth = self.auth_header();
        let resp = self.client.delete(&url, &[("Authorization", &auth)])?;
        map_http_status(resp)?;
        Ok(())
    }
}


