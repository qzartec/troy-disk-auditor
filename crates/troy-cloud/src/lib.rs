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

#[must_use]
pub const fn crate_name() -> &'static str {
    "troy-cloud"
}


