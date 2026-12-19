//! Core traits, data types, error taxonomy, and thread-safe in-memory mocks
//! for transport-agnostic cloud storage integrations.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use troy_model::ScanTree;

use crate::providers::entries_to_scan_tree;

/// Supported cloud storage providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CloudProviderKind {
    GoogleDrive,
    Dropbox,
    OneDrive,
    Box,
}

impl CloudProviderKind {
    /// Human-readable provider name.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::GoogleDrive => "Google Drive",
            Self::Dropbox => "Dropbox",
            Self::OneDrive => "OneDrive",
            Self::Box => "Box",
        }
    }

    /// OAuth 2.0 authorization endpoint URL.
    #[must_use]
    pub const fn oauth_auth_endpoint(self) -> &'static str {
        match self {
            Self::GoogleDrive => "https://accounts.google.com/o/oauth2/v2/auth",
            Self::Dropbox => "https://www.dropbox.com/oauth2/authorize",
            Self::OneDrive => "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
            Self::Box => "https://account.box.com/api/oauth2/authorize",
        }
    }

    /// OAuth 2.0 token exchange endpoint URL.
    #[must_use]
    pub const fn oauth_token_endpoint(self) -> &'static str {
        match self {
            Self::GoogleDrive => "https://oauth2.googleapis.com/token",
            Self::Dropbox => "https://api.dropboxapi.com/oauth2/token",
            Self::OneDrive => "https://login.microsoftonline.com/common/oauth2/v2.0/token",
            Self::Box => "https://api.box.com/oauth2/token",
        }
    }

    /// Default OAuth 2.0 scopes requested for auditing and deletion.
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

/// Connected cloud account metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudAccount {
    pub id: String,
    pub provider: CloudProviderKind,
    pub email: String,
    pub display_name: String,
}

/// Storage quota reported by a cloud provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CloudQuota {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub trash_bytes: u64,
}

impl CloudQuota {
    /// Remaining available storage bytes, saturating at zero.
    #[must_use]
    pub const fn available_bytes(self) -> u64 {
        self.total_bytes.saturating_sub(self.used_bytes)
    }
}

/// Normalized file or directory entry returned by any cloud provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudEntry {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub modified_rfc3339: Option<String>,
}

/// Raw HTTP response returned by [`CloudHttpClient`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// Captured HTTP request recorded by [`MockCloudHttpClient`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequestRecord {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

/// Errors produced by cloud OAuth, HTTP transport, retry, and provider parsing layers.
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

/// Transport-agnostic synchronous HTTP client abstraction.
pub trait CloudHttpClient: Send + Sync {
    /// Sends an HTTP `GET` request.
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, CloudError>;

    /// Sends an HTTP `POST` request with a JSON body.
    fn post_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<HttpResponse, CloudError>;

    /// Sends an HTTP `DELETE` request.
    fn delete(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, CloudError>;
}

/// Deterministic FIFO mock implementation of [`CloudHttpClient`] with request logging.
///
/// Safe for concurrent test execution with no global mutable state.
#[derive(Debug, Default)]
pub struct MockCloudHttpClient {
    responses: Mutex<VecDeque<Result<HttpResponse, CloudError>>>,
    requests: Mutex<Vec<HttpRequestRecord>>,
}

impl MockCloudHttpClient {
    /// Creates an empty mock client.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a mock client preloaded with deterministic responses.
    #[must_use]
    pub fn with_responses(responses: Vec<Result<HttpResponse, CloudError>>) -> Self {
        Self {
            responses: Mutex::new(VecDeque::from(responses)),
            requests: Mutex::new(Vec::new()),
        }
    }

    /// Enqueues a raw response or error result.
    pub fn push_response(&self, resp: Result<HttpResponse, CloudError>) {
        self.responses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back(resp);
    }

    /// Enqueues a successful HTTP response with empty headers.
    pub fn push_ok(&self, status: u16, body: impl Into<String>) {
        self.push_response(Ok(HttpResponse {
            status,
            headers: Vec::new(),
            body: body.into(),
        }));
    }

    /// Enqueues a transport/cloud error.
    pub fn push_err(&self, err: CloudError) {
        self.push_response(Err(err));
    }

    /// Returns a snapshot of all recorded HTTP requests in order.
    #[must_use]
    pub fn requests(&self) -> Vec<HttpRequestRecord> {
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Number of HTTP requests recorded so far.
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

/// Credential storage abstraction for OAuth access/refresh tokens.
pub trait SecretStore: Send + Sync {
    /// Persists a token for `account_id`.
    fn save_token(&self, account_id: &str, token: &str) -> Result<(), CloudError>;

    /// Loads a stored token for `account_id`, returning `Ok(None)` if absent.
    fn load_token(&self, account_id: &str) -> Result<Option<String>, CloudError>;

    /// Removes any stored token for `account_id`.
    fn delete_token(&self, account_id: &str) -> Result<(), CloudError>;
}

/// In-memory thread-safe mock implementation of [`SecretStore`].
#[derive(Debug, Default)]
pub struct MockSecretStore {
    tokens: Mutex<HashMap<String, String>>,
}

impl MockSecretStore {
    /// Creates an empty in-memory secret store.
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

/// Unified interface implemented by every cloud storage provider.
pub trait CloudProvider: Send + Sync {
    /// Returns the provider kind identifier.
    fn kind(&self) -> CloudProviderKind;

    /// Fetches storage quota details for the authenticated account.
    fn fetch_quota(&self) -> Result<CloudQuota, CloudError>;

    /// Lists all files and folders visible to the authenticated account.
    fn list_all_entries(&self) -> Result<Vec<CloudEntry>, CloudError>;

    /// Deletes a remote file or folder by provider identifier (or path for Dropbox).
    fn delete_entry(&self, entry_id: &str, is_dir: bool) -> Result<(), CloudError>;

    /// Scans the remote account into a [`ScanTree`] tagged with
    /// [`troy_model::SourceKind::CloudRemote`].
    fn scan_to_tree(&self, account: &CloudAccount) -> Result<ScanTree, CloudError> {
        let quota = self.fetch_quota()?;
        let entries = self.list_all_entries()?;
        Ok(entries_to_scan_tree(account, &quota, &entries))
    }
}


