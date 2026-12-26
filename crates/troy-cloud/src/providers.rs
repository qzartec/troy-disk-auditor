use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::Deserialize;
use troy_model::{NodeFlags, NodeId, ScanTree, SourceKind};

use crate::oauth::push_percent_encoded;
use crate::retry::{parse_retry_after, AccountTokenCoordinator, ResilientCloudClient};
use crate::secret_store::ZeroizingString;
use crate::traits::{
    truncate_sanitized_detail, CloudAccount, CloudEntry, CloudError, CloudHttpClient,
    CloudProvider, CloudProviderKind, CloudQuota, HttpResponse, UploadChunkOutcome, UploadSession,
    MAX_ERROR_DETAIL_CHARS,
};

const DEFAULT_RETRY_AFTER_SECS: u64 = 1;

fn extract_provider_error_message(body: &str) -> String {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(body) {
        if let Some(msg) = val
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(serde_json::Value::as_str)
        {
            return truncate_sanitized_detail(msg, MAX_ERROR_DETAIL_CHARS);
        }
        if let Some(msg) = val.get("error_summary").and_then(serde_json::Value::as_str) {
            return truncate_sanitized_detail(msg, MAX_ERROR_DETAIL_CHARS);
        }
        if let Some(msg) = val.get("message").and_then(serde_json::Value::as_str) {
            return truncate_sanitized_detail(msg, MAX_ERROR_DETAIL_CHARS);
        }
        if let Some(msg) = val
            .get("error_description")
            .and_then(serde_json::Value::as_str)
        {
            return truncate_sanitized_detail(msg, MAX_ERROR_DETAIL_CHARS);
        }
    }
    truncate_sanitized_detail(body, MAX_ERROR_DETAIL_CHARS)
}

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
            message: extract_provider_error_message(&resp.body),
        }),
    }
}

fn parse_json<T: for<'de> Deserialize<'de>>(body: &str, context: &str) -> Result<T, CloudError> {
    serde_json::from_str(body).map_err(|e| CloudError::Parse(format!("{context}: {e}")))
}

fn parse_u64_field(value: &Option<serde_json::Value>) -> u64 {
    match value {
        Some(serde_json::Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(serde_json::Value::String(s)) => s.parse::<u64>().unwrap_or(0),
        _ => 0,
    }
}

fn encode_path_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    push_percent_encoded(&mut out, segment);
    out
}

fn parse_origin(url: &str) -> Option<(String, String, u16)> {
    let (scheme_raw, rest) = url.split_once("://")?;
    let scheme = scheme_raw.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "https" => 443,
        "http" => 80,
        _ => return None,
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let (host, port) = if let Some((h, p_str)) = authority.rsplit_once(':') {
        let p = p_str.parse::<u16>().ok()?;
        (h.to_ascii_lowercase(), p)
    } else {
        (authority.to_ascii_lowercase(), default_port)
    };
    if host.is_empty() {
        return None;
    }
    Some((scheme, host, port))
}

pub(crate) fn validate_same_origin(base_url: &str, candidate_url: &str) -> Result<(), CloudError> {
    let expected = parse_origin(base_url).ok_or_else(|| {
        CloudError::SecurityViolation("invalid provider base_url origin".to_string())
    })?;
    let actual = parse_origin(candidate_url).ok_or_else(|| {
        CloudError::SecurityViolation("malformed pagination URL origin".to_string())
    })?;
    if expected != actual {
        return Err(CloudError::SecurityViolation(
            "cross-origin pagination link rejected to prevent Bearer token leakage".to_string(),
        ));
    }
    Ok(())
}

fn find_header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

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
        if entry.is_shortcut {
            flags.insert(NodeFlags::SYMLINK);
        }
        let node_id = tree
            .add_child(parent_node, &entry.name, flags, 0, 0)
            .unwrap_or(NodeId::ROOT);
        if node_id != NodeId::ROOT {
            tree.set_remote_id(node_id, entry.id.clone());
        }
        visiting.remove(entry.id.as_str());
        dir_nodes.insert(entry.id.as_str(), node_id);
        node_id
    }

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
        if entry.is_shortcut {
            flags.insert(NodeFlags::SYMLINK);
        }
        if let Ok(node_id) = tree.add_child(
            parent_node,
            &entry.name,
            flags,
            entry.size_bytes,
            entry.size_bytes,
        ) {
            tree.set_remote_id(node_id, entry.id.clone());
        }
    }

    tree.recompute_aggregates();
    tree
}

pub struct GoogleDriveProvider<C: CloudHttpClient> {
    client: ResilientCloudClient<C>,
    access_token: ZeroizingString,
    base_url: String,
}

impl<C: CloudHttpClient> GoogleDriveProvider<C> {
    pub const DEFAULT_BASE_URL: &'static str = "https://www.googleapis.com";

    #[must_use]
    pub fn new(client: C, access_token: impl Into<String>) -> Self {
        Self::with_resilient_client(ResilientCloudClient::new(client), access_token)
    }

    #[must_use]
    pub fn with_resilient_client(
        client: ResilientCloudClient<C>,
        access_token: impl Into<String>,
    ) -> Self {
        Self {
            client,
            access_token: ZeroizingString::new(access_token),
            base_url: Self::DEFAULT_BASE_URL.to_string(),
        }
    }

    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into().trim_end_matches('/').to_string();
        self
    }

    #[must_use]
    pub fn with_token_coordinator(mut self, coordinator: Arc<AccountTokenCoordinator>) -> Self {
        self.client = self.client.with_token_coordinator(coordinator);
        self
    }

    fn auth_header(&self) -> String {
        format!("Bearer {}", self.access_token.as_str())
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

#[derive(Deserialize)]
struct GDriveUploadedFile {
    id: String,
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
                "{}/drive/v3/files?q=trashed%3Dfalse&supportsAllDrives=true&includeItemsFromAllDrives=true&pageSize=1000&fields=nextPageToken,files(id,name,mimeType,size,parents,modifiedTime)",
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
                let is_shortcut = f.mime_type == "application/vnd.google-apps.shortcut";
                entries.push(CloudEntry {
                    id: f.id,
                    parent_id: f.parents.into_iter().next(),
                    name: f.name,
                    is_dir,
                    size_bytes: if is_dir || is_shortcut {
                        0
                    } else {
                        parse_u64_field(&f.size)
                    },
                    modified_rfc3339: f.modified_time,
                    is_shortcut,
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
        let encoded_id = encode_path_segment(entry_id);
        let url = format!(
            "{}/drive/v3/files/{encoded_id}?supportsAllDrives=true",
            self.base_url
        );
        let auth = self.auth_header();
        let resp = self
            .client
            .patch_json(&url, &[("Authorization", &auth)], r#"{"trashed":true}"#)?;
        map_http_status(resp)?;
        Ok(())
    }

    fn begin_upload_session(
        &self,
        remote_parent_id: &str,
        file_name: &str,
        total_size: u64,
    ) -> Result<UploadSession, CloudError> {
        let url = format!(
            "{}/upload/drive/v3/files?uploadType=resumable&supportsAllDrives=true",
            self.base_url
        );
        let auth = self.auth_header();
        let meta = if remote_parent_id.is_empty() {
            serde_json::json!({ "name": file_name })
        } else {
            serde_json::json!({ "name": file_name, "parents": [remote_parent_id] })
        };
        let total_str = total_size.to_string();
        let resp = self.client.post_json(
            &url,
            &[
                ("Authorization", &auth),
                ("X-Upload-Content-Length", &total_str),
            ],
            &meta.to_string(),
        )?;
        let session_uri = find_header_value(&resp.headers, "location")
            .map(ToString::to_string);
        let body = map_http_status(resp)?;
        let uri = session_uri
            .filter(|u| !u.is_empty())
            .or_else(|| {
                serde_json::from_str::<serde_json::Value>(&body)
                    .ok()
                    .and_then(|v| v.get("uploadUrl")?.as_str().map(ToString::to_string))
            })
            .ok_or_else(|| {
                CloudError::Parse("google drive resumable session missing Location header".into())
            })?;
        validate_same_origin(&self.base_url, &uri)?;
        Ok(UploadSession {
            provider: CloudProviderKind::GoogleDrive,
            session_id_or_uri: uri,
            remote_parent_id: remote_parent_id.to_string(),
            file_name: file_name.to_string(),
            total_size,
            uploaded_bytes: 0,
        })
    }

    fn upload_chunk(
        &self,
        session: &mut UploadSession,
        offset: u64,
        chunk: &[u8],
        is_final: bool,
    ) -> Result<UploadChunkOutcome, CloudError> {
        let auth = self.auth_header();
        let range = if chunk.is_empty() {
            format!("bytes */{}", session.total_size)
        } else {
            let end = offset.saturating_add(chunk.len() as u64).saturating_sub(1);
            format!("bytes {offset}-{end}/{}", session.total_size)
        };
        let resp = self.client.put_bytes(
            &session.session_id_or_uri,
            &[("Authorization", &auth), ("Content-Range", &range)],
            chunk,
        )?;
        if resp.status == 308 && !is_final {
            let next = offset.saturating_add(chunk.len() as u64);
            return Ok(UploadChunkOutcome::InProgress { next_offset: next });
        }
        let body = map_http_status(resp)?;
        let parsed: GDriveUploadedFile = parse_json(&body, "google drive upload finish")?;
        Ok(UploadChunkOutcome::Completed {
            remote_id: parsed.id,
        })
    }

    fn abort_upload_session(&self, session: &UploadSession) -> Result<(), CloudError> {
        let auth = self.auth_header();
        let resp = self
            .client
            .delete(&session.session_id_or_uri, &[("Authorization", &auth)])?;
        if resp.status == 499 || resp.status == 404 {
            return Ok(());
        }
        map_http_status(resp)?;
        Ok(())
    }
}

pub struct DropboxProvider<C: CloudHttpClient> {
    client: ResilientCloudClient<C>,
    access_token: ZeroizingString,
    base_url: String,
}

impl<C: CloudHttpClient> DropboxProvider<C> {
    pub const DEFAULT_BASE_URL: &'static str = "https://api.dropboxapi.com";

    #[must_use]
    pub fn new(client: C, access_token: impl Into<String>) -> Self {
        Self::with_resilient_client(ResilientCloudClient::new(client), access_token)
    }

    #[must_use]
    pub fn with_resilient_client(
        client: ResilientCloudClient<C>,
        access_token: impl Into<String>,
    ) -> Self {
        Self {
            client,
            access_token: ZeroizingString::new(access_token),
            base_url: Self::DEFAULT_BASE_URL.to_string(),
        }
    }

    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into().trim_end_matches('/').to_string();
        self
    }

    #[must_use]
    pub fn with_token_coordinator(mut self, coordinator: Arc<AccountTokenCoordinator>) -> Self {
        self.client = self.client.with_token_coordinator(coordinator);
        self
    }

    fn auth_header(&self) -> String {
        format!("Bearer {}", self.access_token.as_str())
    }
}

#[derive(Deserialize)]
struct DropboxSpaceUsage {
    used: u64,
    allocation: DropboxAllocation,
}

#[derive(Deserialize)]
struct DropboxAllocation {
    #[serde(rename = ".tag", default)]
    tag: String,
    allocated: Option<u64>,
    user_within_team_space_allocated: Option<u64>,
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
    path_lower: Option<String>,
    #[serde(default)]
    size: u64,
    server_modified: Option<String>,
}

#[derive(Deserialize)]
struct DropboxUploadStartResp {
    session_id: String,
}

#[derive(Deserialize)]
struct DropboxUploadFinishResp {
    id: Option<String>,
    path_lower: Option<String>,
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
        let total_bytes = if parsed.allocation.tag == "team" {
            parsed
                .allocation
                .user_within_team_space_allocated
                .or(parsed.allocation.allocated)
                .unwrap_or(0)
        } else {
            parsed.allocation.allocated.unwrap_or(0)
        };
        Ok(CloudQuota {
            total_bytes,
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
                if e.tag == "deleted" {
                    continue;
                }
                let is_dir = e.tag == "folder";
                let Some(path_lower) = e.path_lower.or(e.id) else {
                    continue;
                };
                let parent_id = dropbox_parent_path(&path_lower);
                entries.push(CloudEntry {
                    id: path_lower,
                    parent_id,
                    name: e.name,
                    is_dir,
                    size_bytes: if is_dir { 0 } else { e.size },
                    modified_rfc3339: e.server_modified,
                    is_shortcut: false,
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

    fn begin_upload_session(
        &self,
        remote_parent_id: &str,
        file_name: &str,
        total_size: u64,
    ) -> Result<UploadSession, CloudError> {
        let url = format!("{}/2/files/upload_session/start", self.base_url);
        let auth = self.auth_header();
        let resp = self.client.post_bytes(
            &url,
            &[
                ("Authorization", &auth),
                ("Dropbox-API-Arg", r#"{"close":false}"#),
                ("Content-Type", "application/octet-stream"),
            ],
            &[],
        )?;
        let body = map_http_status(resp)?;
        let parsed: DropboxUploadStartResp = parse_json(&body, "dropbox upload_session/start")?;
        Ok(UploadSession {
            provider: CloudProviderKind::Dropbox,
            session_id_or_uri: parsed.session_id,
            remote_parent_id: remote_parent_id.to_string(),
            file_name: file_name.to_string(),
            total_size,
            uploaded_bytes: 0,
        })
    }

    fn upload_chunk(
        &self,
        session: &mut UploadSession,
        offset: u64,
        chunk: &[u8],
        is_final: bool,
    ) -> Result<UploadChunkOutcome, CloudError> {
        let auth = self.auth_header();
        if is_final {
            let dest_path = if session.remote_parent_id.is_empty() || session.remote_parent_id == "/"
            {
                format!("/{}", session.file_name)
            } else {
                format!(
                    "{}/{}",
                    session.remote_parent_id.trim_end_matches('/'),
                    session.file_name
                )
            };
            let arg = serde_json::json!({
                "cursor": {
                    "session_id": session.session_id_or_uri,
                    "offset": offset
                },
                "commit": {
                    "path": dest_path,
                    "mode": "overwrite",
                    "autorename": false,
                    "mute": false
                }
            })
            .to_string();
            let url = format!("{}/2/files/upload_session/finish", self.base_url);
            let resp = self.client.post_bytes(
                &url,
                &[
                    ("Authorization", &auth),
                    ("Dropbox-API-Arg", &arg),
                    ("Content-Type", "application/octet-stream"),
                ],
                chunk,
            )?;
            let body = map_http_status(resp)?;
            let parsed: DropboxUploadFinishResp =
                parse_json(&body, "dropbox upload_session/finish")?;
            let remote_id = parsed
                .path_lower
                .or(parsed.id)
                .unwrap_or(dest_path);
            Ok(UploadChunkOutcome::Completed { remote_id })
        } else {
            let arg = serde_json::json!({
                "cursor": {
                    "session_id": session.session_id_or_uri,
                    "offset": offset
                },
                "close": false
            })
            .to_string();
            let url = format!("{}/2/files/upload_session/append_v2", self.base_url);
            let resp = self.client.post_bytes(
                &url,
                &[
                    ("Authorization", &auth),
                    ("Dropbox-API-Arg", &arg),
                    ("Content-Type", "application/octet-stream"),
                ],
                chunk,
            )?;
            map_http_status(resp)?;
            Ok(UploadChunkOutcome::InProgress {
                next_offset: offset.saturating_add(chunk.len() as u64),
            })
        }
    }

    fn abort_upload_session(&self, session: &UploadSession) -> Result<(), CloudError> {
        let auth = self.auth_header();
        let arg = serde_json::json!({
            "cursor": {
                "session_id": session.session_id_or_uri,
                "offset": session.uploaded_bytes
            },
            "close": true
        })
        .to_string();
        let url = format!("{}/2/files/upload_session/append_v2", self.base_url);
        let resp = self.client.post_bytes(
            &url,
            &[
                ("Authorization", &auth),
                ("Dropbox-API-Arg", &arg),
                ("Content-Type", "application/octet-stream"),
            ],
            &[],
        )?;
        if resp.status == 404 {
            return Ok(());
        }
        map_http_status(resp)?;
        Ok(())
    }
}

pub struct OneDriveProvider<C: CloudHttpClient> {
    client: ResilientCloudClient<C>,
    access_token: ZeroizingString,
    base_url: String,
}

impl<C: CloudHttpClient> OneDriveProvider<C> {
    pub const DEFAULT_BASE_URL: &'static str = "https://graph.microsoft.com";

    #[must_use]
    pub fn new(client: C, access_token: impl Into<String>) -> Self {
        Self::with_resilient_client(ResilientCloudClient::new(client), access_token)
    }

    #[must_use]
    pub fn with_resilient_client(
        client: ResilientCloudClient<C>,
        access_token: impl Into<String>,
    ) -> Self {
        Self {
            client,
            access_token: ZeroizingString::new(access_token),
            base_url: Self::DEFAULT_BASE_URL.to_string(),
        }
    }

    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into().trim_end_matches('/').to_string();
        self
    }

    #[must_use]
    pub fn with_token_coordinator(mut self, coordinator: Arc<AccountTokenCoordinator>) -> Self {
        self.client = self.client.with_token_coordinator(coordinator);
        self
    }

    fn auth_header(&self) -> String {
        format!("Bearer {}", self.access_token.as_str())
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
    #[serde(default)]
    name: String,
    #[serde(default)]
    size: u64,
    folder: Option<serde_json::Value>,
    root: Option<serde_json::Value>,
    deleted: Option<serde_json::Value>,
    #[serde(rename = "parentReference")]
    parent_reference: Option<OneDriveParentRef>,
    #[serde(rename = "lastModifiedDateTime")]
    last_modified: Option<String>,
}

#[derive(Deserialize)]
struct OneDriveParentRef {
    id: Option<String>,
}

#[derive(Deserialize)]
struct OneDriveUploadSessionResp {
    #[serde(rename = "uploadUrl")]
    upload_url: String,
}

#[derive(Deserialize)]
struct OneDriveUploadedItem {
    id: String,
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
        let mut seen_urls = HashSet::new();
        let mut next_url = Some(format!(
            "{}/v1.0/me/drive/root/delta?$select=id,name,size,folder,file,deleted,parentReference,lastModifiedDateTime",
            self.base_url
        ));

        while let Some(url) = next_url {
            if !seen_urls.insert(url.clone()) {
                break;
            }
            let resp = self.client.get(&url, &[("Authorization", &auth)])?;
            let body = map_http_status(resp)?;
            let parsed: OneDriveListResp = parse_json(&body, "onedrive delta")?;
            for item in parsed.value {
                if item.deleted.is_some() || item.root.is_some() {
                    continue;
                }
                let is_dir = item.folder.is_some();
                let parent_id = item.parent_reference.and_then(|p| p.id);
                entries.push(CloudEntry {
                    id: item.id,
                    parent_id,
                    name: item.name,
                    is_dir,
                    size_bytes: if is_dir { 0 } else { item.size },
                    modified_rfc3339: item.last_modified,
                    is_shortcut: false,
                });
            }
            next_url = match parsed.next_link.filter(|s| !s.is_empty()) {
                Some(candidate) => {
                    validate_same_origin(&self.base_url, &candidate)?;
                    Some(candidate)
                }
                None => None,
            };
        }

        Ok(entries)
    }

    fn delete_entry(&self, entry_id: &str, _is_dir: bool) -> Result<(), CloudError> {
        let encoded_id = encode_path_segment(entry_id);
        let url = format!("{}/v1.0/me/drive/items/{encoded_id}", self.base_url);
        let auth = self.auth_header();
        let resp = self.client.delete(&url, &[("Authorization", &auth)])?;
        map_http_status(resp)?;
        Ok(())
    }

    fn begin_upload_session(
        &self,
        remote_parent_id: &str,
        file_name: &str,
        total_size: u64,
    ) -> Result<UploadSession, CloudError> {
        let encoded_name = encode_path_segment(file_name);
        let url = if remote_parent_id.is_empty() || remote_parent_id == "root" {
            format!(
                "{}/v1.0/me/drive/root:/{encoded_name}:/createUploadSession",
                self.base_url
            )
        } else {
            let encoded_parent = encode_path_segment(remote_parent_id);
            format!(
                "{}/v1.0/me/drive/items/{encoded_parent}:/{encoded_name}:/createUploadSession",
                self.base_url
            )
        };
        let auth = self.auth_header();
        let payload = serde_json::json!({
            "item": {
                "@microsoft.graph.conflictBehavior": "replace",
                "name": file_name
            }
        })
        .to_string();
        let resp = self
            .client
            .post_json(&url, &[("Authorization", &auth)], &payload)?;
        let body = map_http_status(resp)?;
        let parsed: OneDriveUploadSessionResp =
            parse_json(&body, "onedrive createUploadSession")?;
        validate_same_origin(&self.base_url, &parsed.upload_url)?;
        Ok(UploadSession {
            provider: CloudProviderKind::OneDrive,
            session_id_or_uri: parsed.upload_url,
            remote_parent_id: remote_parent_id.to_string(),
            file_name: file_name.to_string(),
            total_size,
            uploaded_bytes: 0,
        })
    }

    fn upload_chunk(
        &self,
        session: &mut UploadSession,
        offset: u64,
        chunk: &[u8],
        is_final: bool,
    ) -> Result<UploadChunkOutcome, CloudError> {
        let range = if chunk.is_empty() {
            format!("bytes */{}", session.total_size)
        } else {
            let end = offset.saturating_add(chunk.len() as u64).saturating_sub(1);
            format!("bytes {offset}-{end}/{}", session.total_size)
        };
        let resp = self.client.put_bytes(
            &session.session_id_or_uri,
            &[("Content-Range", &range)],
            chunk,
        )?;
        if resp.status == 202 && !is_final {
            return Ok(UploadChunkOutcome::InProgress {
                next_offset: offset.saturating_add(chunk.len() as u64),
            });
        }
        let body = map_http_status(resp)?;
        let parsed: OneDriveUploadedItem = parse_json(&body, "onedrive upload finish")?;
        Ok(UploadChunkOutcome::Completed {
            remote_id: parsed.id,
        })
    }

    fn abort_upload_session(&self, session: &UploadSession) -> Result<(), CloudError> {
        let resp = self.client.delete(&session.session_id_or_uri, &[])?;
        if resp.status == 404 {
            return Ok(());
        }
        map_http_status(resp)?;
        Ok(())
    }
}

pub struct BoxProvider<C: CloudHttpClient> {
    client: ResilientCloudClient<C>,
    access_token: ZeroizingString,
    base_url: String,
}

impl<C: CloudHttpClient> BoxProvider<C> {
    pub const DEFAULT_BASE_URL: &'static str = "https://api.box.com";

    #[must_use]
    pub fn new(client: C, access_token: impl Into<String>) -> Self {
        Self::with_resilient_client(ResilientCloudClient::new(client), access_token)
    }

    #[must_use]
    pub fn with_resilient_client(
        client: ResilientCloudClient<C>,
        access_token: impl Into<String>,
    ) -> Self {
        Self {
            client,
            access_token: ZeroizingString::new(access_token),
            base_url: Self::DEFAULT_BASE_URL.to_string(),
        }
    }

    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into().trim_end_matches('/').to_string();
        self
    }

    #[must_use]
    pub fn with_token_coordinator(mut self, coordinator: Arc<AccountTokenCoordinator>) -> Self {
        self.client = self.client.with_token_coordinator(coordinator);
        self
    }

    fn auth_header(&self) -> String {
        format!("Bearer {}", self.access_token.as_str())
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

#[derive(Deserialize)]
struct BoxUploadSessionResp {
    id: String,
}

#[derive(Deserialize)]
struct BoxUploadCommitResp {
    #[serde(default)]
    entries: Vec<BoxItem>,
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
        let mut visited_folders = HashSet::new();

        while let Some(folder_id) = folders_to_visit.pop() {
            if !visited_folders.insert(folder_id.clone()) {
                continue;
            }
            let encoded_folder = encode_path_segment(&folder_id);
            let mut offset = 0usize;
            loop {
                let url = format!(
                    "{}/2.0/folders/{encoded_folder}/items?limit=100&offset={offset}",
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
                        is_shortcut: false,
                    });
                }

                offset = offset.saturating_add(page_count);
                if page_count == 0 || offset >= parsed.total_count {
                    break;
                }
            }
        }

        Ok(entries)
    }

    fn delete_entry(&self, entry_id: &str, is_dir: bool) -> Result<(), CloudError> {
        let encoded_id = encode_path_segment(entry_id);
        let url = if is_dir {
            format!("{}/2.0/folders/{encoded_id}?recursive=true", self.base_url)
        } else {
            format!("{}/2.0/files/{encoded_id}", self.base_url)
        };
        let auth = self.auth_header();
        let resp = self.client.delete(&url, &[("Authorization", &auth)])?;
        map_http_status(resp)?;
        Ok(())
    }

    fn begin_upload_session(
        &self,
        remote_parent_id: &str,
        file_name: &str,
        total_size: u64,
    ) -> Result<UploadSession, CloudError> {
        let folder_id = if remote_parent_id.is_empty() {
            "0"
        } else {
            remote_parent_id
        };
        let url = format!("{}/api/2.0/files/upload_sessions", self.base_url);
        let auth = self.auth_header();
        let payload = serde_json::json!({
            "folder_id": folder_id,
            "file_size": total_size,
            "file_name": file_name
        })
        .to_string();
        let resp = self
            .client
            .post_json(&url, &[("Authorization", &auth)], &payload)?;
        let body = map_http_status(resp)?;
        let parsed: BoxUploadSessionResp = parse_json(&body, "box upload_sessions")?;
        Ok(UploadSession {
            provider: CloudProviderKind::Box,
            session_id_or_uri: parsed.id,
            remote_parent_id: folder_id.to_string(),
            file_name: file_name.to_string(),
            total_size,
            uploaded_bytes: 0,
        })
    }

    fn upload_chunk(
        &self,
        session: &mut UploadSession,
        offset: u64,
        chunk: &[u8],
        is_final: bool,
    ) -> Result<UploadChunkOutcome, CloudError> {
        let auth = self.auth_header();
        let encoded_sid = encode_path_segment(&session.session_id_or_uri);
        let part_url = format!("{}/api/2.0/files/upload_sessions/{encoded_sid}", self.base_url);
        let range = if chunk.is_empty() {
            format!("bytes */{}", session.total_size)
        } else {
            let end = offset.saturating_add(chunk.len() as u64).saturating_sub(1);
            format!("bytes {offset}-{end}/{}", session.total_size)
        };
        let resp = self.client.put_bytes(
            &part_url,
            &[("Authorization", &auth), ("Content-Range", &range)],
            chunk,
        )?;
        map_http_status(resp)?;
        let next_offset = offset.saturating_add(chunk.len() as u64);
        if !is_final {
            return Ok(UploadChunkOutcome::InProgress { next_offset });
        }

        let commit_url = format!(
            "{}/api/2.0/files/upload_sessions/{encoded_sid}/commit",
            self.base_url
        );
        let commit_resp = self
            .client
            .post_json(&commit_url, &[("Authorization", &auth)], "{}")?;
        let commit_body = map_http_status(commit_resp)?;
        let parsed: BoxUploadCommitResp = parse_json(&commit_body, "box upload commit")?;
        let remote_id = parsed
            .entries
            .into_iter()
            .next()
            .map(|e| e.id)
            .unwrap_or_else(|| session.session_id_or_uri.clone());
        Ok(UploadChunkOutcome::Completed { remote_id })
    }

    fn abort_upload_session(&self, session: &UploadSession) -> Result<(), CloudError> {
        let auth = self.auth_header();
        let encoded_sid = encode_path_segment(&session.session_id_or_uri);
        let url = format!("{}/api/2.0/files/upload_sessions/{encoded_sid}", self.base_url);
        let resp = self.client.delete(&url, &[("Authorization", &auth)])?;
        if resp.status == 404 {
            return Ok(());
        }
        map_http_status(resp)?;
        Ok(())
    }
}


