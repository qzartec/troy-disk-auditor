pub mod http_ureq;
pub mod oauth;
pub mod providers;
pub mod retry;
pub mod secret_store;
pub mod traits;

pub use http_ureq::{
    UreqClientConfig, UreqCloudHttpClient, DEFAULT_CONNECT_TIMEOUT_SECS,
    DEFAULT_MAX_RESPONSE_BYTES, DEFAULT_READ_TIMEOUT_SECS,
};
pub use oauth::{
    base64url_encode, build_authorize_url, exchange_authorization_code, generate_pkce_from_bytes,
    parse_callback_query, refresh_access_token, sha256, LoopbackOAuthListener, OAuthTokenResponse,
    PkceChallenge,
};
pub use providers::{
    entries_to_scan_tree, BoxProvider, DropboxProvider, GoogleDriveProvider, OneDriveProvider,
};
pub use retry::{
    cooperative_sleep, execute_with_retry, is_retryable_http_status, is_socket_reset_error,
    parse_retry_after, parse_retry_after_ms, AccountTokenCoordinator, ResilientCloudClient,
    RetryPolicy, COOPERATIVE_SLEEP_QUANTUM_MS, MAX_RETRY_AFTER_MS,
};
pub use secret_store::{constant_time_str_eq, OsSecretStore, ZeroizingString};
pub use traits::{
    truncate_sanitized_detail, upload_bytes_resumable, CloudAccount, CloudCancellationToken,
    CloudEntry, CloudError, CloudHttpClient, CloudProvider, CloudProviderKind, CloudQuota,
    CloudUploadSessionGuard, HttpRequestRecord, HttpResponse, MockCloudHttpClient, MockSecretStore,
    SecretStore, UploadChunkOutcome, UploadSession, MAX_ERROR_DETAIL_CHARS,
};

#[must_use]
pub const fn crate_name() -> &'static str {
    "troy-cloud"
}


