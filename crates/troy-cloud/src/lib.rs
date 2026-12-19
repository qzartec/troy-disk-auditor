//! Optional cloud storage provider integrations (Phase 5, behind `cloud` feature).
//!
//! Transport-agnostic layer supporting Google Drive, Dropbox, OneDrive, and Box
//! with pure-Rust OAuth 2.0 PKCE (RFC 7636) and `429 Retry-After` backoff.

pub mod oauth;
pub mod providers;
pub mod retry;
pub mod traits;

pub use oauth::{
    base64url_encode, build_authorize_url, generate_pkce_from_bytes, parse_callback_query, sha256,
    PkceChallenge,
};
pub use providers::{
    entries_to_scan_tree, BoxProvider, DropboxProvider, GoogleDriveProvider, OneDriveProvider,
};
pub use retry::{execute_with_retry, parse_retry_after, RetryPolicy};
pub use traits::{
    CloudAccount, CloudEntry, CloudError, CloudHttpClient, CloudProvider, CloudProviderKind,
    CloudQuota, HttpRequestRecord, HttpResponse, MockCloudHttpClient, MockSecretStore, SecretStore,
};

/// Returns the crate identifier for workspace bootstrap checks.
#[must_use]
pub const fn crate_name() -> &'static str {
    "troy-cloud"
}


