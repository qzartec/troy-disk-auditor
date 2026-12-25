use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use troy_model::ScanTree;

use crate::providers::entries_to_scan_tree;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CloudProviderKind {
    GoogleDrive,
    Dropbox,
    OneDrive,
    Box,
}

impl CloudProviderKind {
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::GoogleDrive => "Google Drive",
            Self::Dropbox => "Dropbox",
            Self::OneDrive => "OneDrive",
            Self::Box => "Box",
        }
    }

    #[must_use]
    pub const fn oauth_auth_endpoint(self) -> &'static str {
        match self {
            Self::GoogleDrive => "https://accounts.google.com/o/oauth2/v2/auth",
            Self::Dropbox => "https://www.dropbox.com/oauth2/authorize",
            Self::OneDrive => "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
            Self::Box => "https://account.box.com/api/oauth2/authorize",
        }
    }

    #[must_use]
    pub const fn oauth_token_endpoint(self) -> &'static str {
        match self {
            Self::GoogleDrive => "https://oauth2.googleapis.com/token",
            Self::Dropbox => "https://api.dropboxapi.com/oauth2/token",
            Self::OneDrive => "https://login.microsoftonline.com/common/oauth2/v2.0/token",
            Self::Box => "https://api.box.com/oauth2/token",
        }
    }

    #[must_use]
    pub const fn default_scopes(self) -> &'static [&'static str] {
        match self {
            Self::GoogleDrive => &[
                "https://www.googleapis.com/auth/drive.readonly",
                "https://www.googleapis.com/auth/drive.file",
            ],
            Self::Dropbox => &["files.metadata.read", "files.content.write", "account_info.read"],
            Self::OneDrive => &["Files.ReadWrite", "User.Read", "offline_access"],
            Self::Box => &["root_readwrite"],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudAccount {
    pub id: String,
    pub provider: CloudProviderKind,
    pub email: String,
    pub display_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CloudQuota {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub trash_bytes: u64,
}

impl CloudQuota {
    #[must_use]
    pub const fn available_bytes(self) -> u64 {
        self.total_bytes.saturating_sub(self.used_bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudEntry {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub modified_rfc3339: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequestRecord {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CloudError {
    #[error("rate limited; retry after {retry_after_secs}s")]
    RateLimited { retry_after_secs: u64 },
    #[error("unauthorized")]
    Unauthorized,
    #[error("resource not found")]
    NotFound,
    #[error("network error: {0}")]
    Network(String),
    #[error("API error (status {status}): {message}")]
    Api { status: u16, message: String },
    #[error("parse error: {0}")]
    Parse(String),
}

pub trait CloudHttpClient: Send + Sync {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, CloudError>;

    fn post_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<HttpResponse, CloudError>;

    fn delete(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, CloudError>;
}

#[derive(Debug, Default)]
pub struct MockCloudHttpClient {
    responses: Mutex<VecDeque<Result<HttpResponse, CloudError>>>,
    requests: Mutex<Vec<HttpRequestRecord>>,
}

impl MockCloudHttpClient {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_responses(responses: Vec<Result<HttpResponse, CloudError>>) -> Self {
        Self {
            responses: Mutex::new(VecDeque::from(responses)),
            requests: Mutex::new(Vec::new()),
        }
    }

    pub fn push_response(&self, resp: Result<HttpResponse, CloudError>) {
        self.responses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back(resp);
    }

    pub fn push_ok(&self, status: u16, body: impl Into<String>) {
        self.push_response(Ok(HttpResponse {
            status,
            headers: Vec::new(),
            body: body.into(),
        }));
    }

    pub fn push_err(&self, err: CloudError) {
        self.push_response(Err(err));
    }

    #[must_use]
    pub fn requests(&self) -> Vec<HttpRequestRecord> {
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    #[must_use]
    pub fn request_count(&self) -> usize {
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    fn record_and_pop(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<String>,
    ) -> Result<HttpResponse, CloudError> {
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(HttpRequestRecord {
                method: method.to_string(),
                url: url.to_string(),
                headers: headers
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                    .collect(),
                body,
            });
        self.responses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop_front()
            .unwrap_or_else(|| {
                Err(CloudError::Network(
                    "mock HTTP client queue is empty".to_string(),
                ))
            })
    }
}

impl CloudHttpClient for MockCloudHttpClient {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, CloudError> {
        self.record_and_pop("GET", url, headers, None)
    }

    fn post_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<HttpResponse, CloudError> {
        self.record_and_pop("POST", url, headers, Some(body.to_string()))
    }

    fn delete(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, CloudError> {
        self.record_and_pop("DELETE", url, headers, None)
    }
}

pub trait SecretStore: Send + Sync {
    fn save_token(&self, account_id: &str, token: &str) -> Result<(), CloudError>;

    fn load_token(&self, account_id: &str) -> Result<Option<String>, CloudError>;

    fn delete_token(&self, account_id: &str) -> Result<(), CloudError>;
}

#[derive(Debug, Default)]
pub struct MockSecretStore {
    tokens: Mutex<HashMap<String, String>>,
}

impl MockSecretStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for MockSecretStore {
    fn save_token(&self, account_id: &str, token: &str) -> Result<(), CloudError> {
        self.tokens
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(account_id.to_string(), token.to_string());
        Ok(())
    }

    fn load_token(&self, account_id: &str) -> Result<Option<String>, CloudError> {
        Ok(self
            .tokens
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(account_id)
            .cloned())
    }

    fn delete_token(&self, account_id: &str) -> Result<(), CloudError> {
        self.tokens
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(account_id);
        Ok(())
    }
}

pub trait CloudProvider: Send + Sync {
    fn kind(&self) -> CloudProviderKind;

    fn fetch_quota(&self) -> Result<CloudQuota, CloudError>;

    fn list_all_entries(&self) -> Result<Vec<CloudEntry>, CloudError>;

    fn delete_entry(&self, entry_id: &str, is_dir: bool) -> Result<(), CloudError>;

    fn scan_to_tree(&self, account: &CloudAccount) -> Result<ScanTree, CloudError> {
        let quota = self.fetch_quota()?;
        let entries = self.list_all_entries()?;
        Ok(entries_to_scan_tree(account, &quota, &entries))
    }
}


