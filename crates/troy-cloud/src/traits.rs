use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use troy_model::{
    redact_secrets, ErrorSubsystem, FailureSide, OperationStage, PlatformErrorCode,
    RetryAttemptRecord, RichError, RichErrorCode, ScanTree,
};

use crate::providers::entries_to_scan_tree;

pub const MAX_ERROR_DETAIL_CHARS: usize = 512;

#[derive(Debug, Clone, Default)]
pub struct CloudCancellationToken {
    cancelled: Arc<AtomicBool>,
}

impl CloudCancellationToken {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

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
            Self::GoogleDrive => &["https://www.googleapis.com/auth/drive"],
            Self::Dropbox => &["files.metadata.read", "files.content.write", "account_info.read"],
            Self::OneDrive => &["Files.ReadWrite", "User.Read", "offline_access"],
            Self::Box => &["root_readwrite"],
        }
    }

    #[must_use]
    pub const fn oauth_client_id_env_var(self) -> &'static str {
        match self {
            Self::GoogleDrive => "TROY_OAUTH_GOOGLE_CLIENT_ID",
            Self::Dropbox => "TROY_OAUTH_DROPBOX_CLIENT_ID",
            Self::OneDrive => "TROY_OAUTH_ONEDRIVE_CLIENT_ID",
            Self::Box => "TROY_OAUTH_BOX_CLIENT_ID",
        }
    }

    pub fn resolve_client_id(self, profile_client_id: Option<&str>) -> Result<String, CloudError> {
        if let Some(id) = profile_client_id {
            let trimmed = id.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }
        let env_key = self.oauth_client_id_env_var();
        if let Ok(val) = std::env::var(env_key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }
        Err(CloudError::Config(format!(
            "missing public PKCE client_id for {}; set {env_key} or configure profile",
            self.display_name()
        )))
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
    #[serde(default)]
    pub is_shortcut: bool,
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
    #[error("auth expired or revoked: {0}")]
    AuthExpiredOrRevoked(String),
    #[error("resource not found")]
    NotFound,
    #[error("network error: {0}")]
    Network(String),
    #[error("API error (status {status}): {message}")]
    Api { status: u16, message: String },
    #[error("parse error: {0}")]
    Parse(String),
    #[error("operation cancelled")]
    Cancelled,
    #[error("security violation: {0}")]
    SecurityViolation(String),
    #[error("configuration error: {0}")]
    Config(String),
    #[error("secret store error: {0}")]
    SecretStore(String),
}

#[must_use]
pub fn truncate_sanitized_detail(raw: &str, max_chars: usize) -> String {
    let redacted = redact_secrets(raw);
    if max_chars == 0 {
        return String::new();
    }
    let mut iter = redacted.char_indices();
    if let Some((cut_idx, _)) = iter.nth(max_chars) {
        let mut truncated = redacted[..cut_idx].to_string();
        truncated.push_str("...");
        truncated
    } else {
        redacted
    }
}

impl CloudError {
    #[must_use]
    pub fn to_rich_error(
        &self,
        stage: OperationStage,
        affected_uri: Option<&str>,
        retry_history: Vec<RetryAttemptRecord>,
    ) -> RichError {
        let (code, subsystem, side, platform_code, summary_key, remediation_key) = match self {
            Self::RateLimited { .. } => (
                RichErrorCode::CloudRateLimited,
                ErrorSubsystem::CloudTransport,
                FailureSide::Cloud,
                Some(PlatformErrorCode::Http {
                    status: 429,
                    provider_code: Some("rate_limited".to_string()),
                    request_id: None,
                }),
                "cloud.error.rate_limited",
                "cloud.remediation.retry_later",
            ),
            Self::Unauthorized => (
                RichErrorCode::CloudAuthExpiredOrRevoked,
                ErrorSubsystem::OAuth2Coordinator,
                FailureSide::Cloud,
                Some(PlatformErrorCode::Http {
                    status: 401,
                    provider_code: Some("unauthorized".to_string()),
                    request_id: None,
                }),
                "cloud.error.unauthorized",
                "cloud.remediation.reauthenticate",
            ),
            Self::AuthExpiredOrRevoked(_) => (
                RichErrorCode::CloudAuthExpiredOrRevoked,
                ErrorSubsystem::OAuth2Coordinator,
                FailureSide::Cloud,
                Some(PlatformErrorCode::Http {
                    status: 401,
                    provider_code: Some("auth_revoked".to_string()),
                    request_id: None,
                }),
                "cloud.error.auth_revoked",
                "cloud.remediation.reauthenticate",
            ),
            Self::NotFound => (
                RichErrorCode::ResourceNotFound,
                ErrorSubsystem::CloudTransport,
                FailureSide::Cloud,
                Some(PlatformErrorCode::Http {
                    status: 404,
                    provider_code: Some("not_found".to_string()),
                    request_id: None,
                }),
                "cloud.error.not_found",
                "cloud.remediation.rescan_remote",
            ),
            Self::Network(_) => (
                RichErrorCode::TransientNetworkFailure,
                ErrorSubsystem::CloudTransport,
                FailureSide::Network,
                None,
                "cloud.error.network",
                "cloud.remediation.check_connection",
            ),
            Self::Api { status, .. } => (
                RichErrorCode::CloudApiRejected,
                ErrorSubsystem::CloudTransport,
                FailureSide::Cloud,
                Some(PlatformErrorCode::Http {
                    status: *status,
                    provider_code: None,
                    request_id: None,
                }),
                "cloud.error.api_rejected",
                "cloud.remediation.inspect_provider_status",
            ),
            Self::Parse(_) => (
                RichErrorCode::CloudApiRejected,
                ErrorSubsystem::CloudTransport,
                FailureSide::Cloud,
                None,
                "cloud.error.parse",
                "cloud.remediation.retry_or_update",
            ),
            Self::Cancelled => (
                RichErrorCode::CancelledByUser,
                ErrorSubsystem::CloudTransport,
                FailureSide::Cloud,
                None,
                "cloud.error.cancelled",
                "cloud.remediation.none",
            ),
            Self::SecurityViolation(_) => (
                RichErrorCode::SafetyVerificationFailed,
                ErrorSubsystem::CloudTransport,
                FailureSide::Cloud,
                None,
                "cloud.error.security_violation",
                "cloud.remediation.abort_untrusted_redirect",
            ),
            Self::Config(_) | Self::SecretStore(_) => (
                RichErrorCode::CloudAuthExpiredOrRevoked,
                ErrorSubsystem::OAuth2Coordinator,
                FailureSide::Config,
                None,
                "cloud.error.config",
                "cloud.remediation.check_oauth_config",
            ),
        };

        let mut err = RichError::new(
            code,
            subsystem,
            stage,
            side,
            summary_key,
            remediation_key,
        )
        .with_technical_detail(truncate_sanitized_detail(
            &self.to_string(),
            MAX_ERROR_DETAIL_CHARS,
        ));

        if let Some(uri) = affected_uri {
            err = err.with_path(uri);
        }
        if let Some(pc) = platform_code {
            err = err.with_platform_code(pc);
        }
        for rec in retry_history {
            err.push_retry_attempt(rec);
        }
        err
    }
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

    fn patch_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<HttpResponse, CloudError> {
        let _ = (url, headers, body);
        Err(CloudError::Network(
            "PATCH not implemented for this CloudHttpClient".to_string(),
        ))
    }

    fn put_bytes(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HttpResponse, CloudError> {
        let _ = (url, headers, body);
        Err(CloudError::Network(
            "PUT not implemented for this CloudHttpClient".to_string(),
        ))
    }

    fn post_bytes(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HttpResponse, CloudError> {
        let _ = (url, headers, body);
        Err(CloudError::Network(
            "POST bytes not implemented for this CloudHttpClient".to_string(),
        ))
    }

    fn post_form(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        form_body: &str,
    ) -> Result<HttpResponse, CloudError> {
        let _ = (url, headers, form_body);
        Err(CloudError::Network(
            "POST form not implemented for this CloudHttpClient".to_string(),
        ))
    }
}

impl<C: CloudHttpClient + ?Sized> CloudHttpClient for &C {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, CloudError> {
        (*self).get(url, headers)
    }

    fn post_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<HttpResponse, CloudError> {
        (*self).post_json(url, headers, body)
    }

    fn delete(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, CloudError> {
        (*self).delete(url, headers)
    }

    fn patch_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<HttpResponse, CloudError> {
        (*self).patch_json(url, headers, body)
    }

    fn put_bytes(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HttpResponse, CloudError> {
        (*self).put_bytes(url, headers, body)
    }

    fn post_bytes(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HttpResponse, CloudError> {
        (*self).post_bytes(url, headers, body)
    }

    fn post_form(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        form_body: &str,
    ) -> Result<HttpResponse, CloudError> {
        (*self).post_form(url, headers, form_body)
    }
}

impl<C: CloudHttpClient + ?Sized> CloudHttpClient for Arc<C> {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, CloudError> {
        self.as_ref().get(url, headers)
    }

    fn post_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<HttpResponse, CloudError> {
        self.as_ref().post_json(url, headers, body)
    }

    fn delete(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, CloudError> {
        self.as_ref().delete(url, headers)
    }

    fn patch_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<HttpResponse, CloudError> {
        self.as_ref().patch_json(url, headers, body)
    }

    fn put_bytes(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HttpResponse, CloudError> {
        self.as_ref().put_bytes(url, headers, body)
    }

    fn post_bytes(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HttpResponse, CloudError> {
        self.as_ref().post_bytes(url, headers, body)
    }

    fn post_form(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        form_body: &str,
    ) -> Result<HttpResponse, CloudError> {
        self.as_ref().post_form(url, headers, form_body)
    }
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

    pub fn push_ok_with_headers(
        &self,
        status: u16,
        headers: Vec<(String, String)>,
        body: impl Into<String>,
    ) {
        self.push_response(Ok(HttpResponse {
            status,
            headers,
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

    fn patch_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<HttpResponse, CloudError> {
        self.record_and_pop("PATCH", url, headers, Some(body.to_string()))
    }

    fn put_bytes(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HttpResponse, CloudError> {
        self.record_and_pop(
            "PUT",
            url,
            headers,
            Some(String::from_utf8_lossy(body).into_owned()),
        )
    }

    fn post_bytes(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HttpResponse, CloudError> {
        self.record_and_pop(
            "POST",
            url,
            headers,
            Some(String::from_utf8_lossy(body).into_owned()),
        )
    }

    fn post_form(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        form_body: &str,
    ) -> Result<HttpResponse, CloudError> {
        self.record_and_pop("POST", url, headers, Some(form_body.to_string()))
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadSession {
    pub provider: CloudProviderKind,
    pub session_id_or_uri: String,
    pub remote_parent_id: String,
    pub file_name: String,
    pub total_size: u64,
    pub uploaded_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadChunkOutcome {
    InProgress { next_offset: u64 },
    Completed { remote_id: String },
}

pub trait CloudProvider: Send + Sync {
    fn kind(&self) -> CloudProviderKind;

    fn fetch_quota(&self) -> Result<CloudQuota, CloudError>;

    fn list_all_entries(&self) -> Result<Vec<CloudEntry>, CloudError>;

    fn delete_entry(&self, entry_id: &str, is_dir: bool) -> Result<(), CloudError>;

    fn begin_upload_session(
        &self,
        remote_parent_id: &str,
        file_name: &str,
        total_size: u64,
    ) -> Result<UploadSession, CloudError>;

    fn upload_chunk(
        &self,
        session: &mut UploadSession,
        offset: u64,
        chunk: &[u8],
        is_final: bool,
    ) -> Result<UploadChunkOutcome, CloudError>;

    fn abort_upload_session(&self, session: &UploadSession) -> Result<(), CloudError>;

    fn scan_to_tree(&self, account: &CloudAccount) -> Result<ScanTree, CloudError> {
        let quota = self.fetch_quota()?;
        let entries = self.list_all_entries()?;
        Ok(entries_to_scan_tree(account, &quota, &entries))
    }
}

pub struct CloudUploadSessionGuard<'a, P: CloudProvider + ?Sized> {
    provider: &'a P,
    session: UploadSession,
    committed: bool,
    aborted: bool,
}

impl<'a, P: CloudProvider + ?Sized> CloudUploadSessionGuard<'a, P> {
    #[must_use]
    pub fn new(provider: &'a P, session: UploadSession) -> Self {
        Self {
            provider,
            session,
            committed: false,
            aborted: false,
        }
    }

    #[must_use]
    pub fn session(&self) -> &UploadSession {
        &self.session
    }

    pub fn session_mut(&mut self) -> &mut UploadSession {
        &mut self.session
    }

    pub fn commit(&mut self) {
        self.committed = true;
    }

    pub fn abort_now(&mut self) -> Result<(), CloudError> {
        if self.committed || self.aborted {
            return Ok(());
        }
        self.aborted = true;
        self.provider.abort_upload_session(&self.session)
    }
}

impl<P: CloudProvider + ?Sized> Drop for CloudUploadSessionGuard<'_, P> {
    fn drop(&mut self) {
        if !self.committed && !self.aborted {
            self.aborted = true;
            let _ = self.provider.abort_upload_session(&self.session);
        }
    }
}

pub fn upload_bytes_resumable<P: CloudProvider + ?Sized>(
    provider: &P,
    remote_parent_id: &str,
    file_name: &str,
    data: &[u8],
    chunk_size: usize,
    cancel: &CloudCancellationToken,
) -> Result<String, CloudError> {
    if cancel.is_cancelled() {
        return Err(CloudError::Cancelled);
    }
    let effective_chunk = chunk_size.max(1);
    let session = provider.begin_upload_session(remote_parent_id, file_name, data.len() as u64)?;
    let mut guard = CloudUploadSessionGuard::new(provider, session);

    if data.is_empty() {
        let outcome = provider.upload_chunk(guard.session_mut(), 0, &[], true)?;
        return match outcome {
            UploadChunkOutcome::Completed { remote_id } => {
                guard.commit();
                Ok(remote_id)
            }
            UploadChunkOutcome::InProgress { .. } => Err(CloudError::Parse(
                "provider did not complete empty upload on final chunk".to_string(),
            )),
        };
    }

    let mut offset: usize = 0;
    let total = data.len();
    while offset < total {
        if cancel.is_cancelled() {
            return Err(CloudError::Cancelled);
        }
        let end = (offset + effective_chunk).min(total);
        let is_final = end == total;
        let outcome =
            provider.upload_chunk(guard.session_mut(), offset as u64, &data[offset..end], is_final)?;
        match outcome {
            UploadChunkOutcome::InProgress { next_offset } => {
                guard.session_mut().uploaded_bytes = next_offset;
                offset = end;
            }
            UploadChunkOutcome::Completed { remote_id } => {
                guard.session_mut().uploaded_bytes = total as u64;
                guard.commit();
                return Ok(remote_id);
            }
        }
    }

    Err(CloudError::Parse(
        "upload finished all chunks without completion confirmation".to_string(),
    ))
}


