use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use troy_model::{PlatformErrorCode, RetryAttemptRecord};

use crate::oauth::refresh_access_token;
use crate::secret_store::ZeroizingString;
use crate::traits::{
    CloudCancellationToken, CloudError, CloudHttpClient, CloudProviderKind, HttpResponse,
    SecretStore,
};

pub const MAX_RETRY_AFTER_MS: u64 = 120_000;
pub const COOPERATIVE_SLEEP_QUANTUM_MS: u64 = 25;

static JITTER_COUNTER: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    pub max_retries: u32,
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
    pub max_retry_after_ms: u64,
    pub fast_retry_on_socket_reset: bool,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 5,
            base_delay_ms: 300,
            max_delay_ms: 10_000,
            max_retry_after_ms: MAX_RETRY_AFTER_MS,
            fast_retry_on_socket_reset: true,
        }
    }
}

#[must_use]
pub fn parse_retry_after(headers: &[(String, String)]) -> Option<u64> {
    parse_retry_after_ms(headers, current_unix_secs()).map(|ms| ms.div_ceil(1000))
}

#[must_use]
pub fn parse_retry_after_ms(headers: &[(String, String)], now_unix_secs: u64) -> Option<u64> {
    if let Some((_, ms_val)) = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("x-ms-retry-after-ms"))
    {
        if let Ok(ms) = ms_val.trim().parse::<u64>() {
            return Some(ms);
        }
    }
    let (_, raw) = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("retry-after"))?;
    let trimmed = raw.trim();
    if let Ok(secs) = trimmed.parse::<u64>() {
        return Some(secs.saturating_mul(1000));
    }
    let target_unix_secs = parse_http_date_unix_secs(trimmed)?;
    let delta_secs = target_unix_secs.saturating_sub(now_unix_secs);
    Some(delta_secs.saturating_mul(1000))
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn parse_http_date_unix_secs(raw: &str) -> Option<u64> {
    let parts: Vec<&str> = raw.split_whitespace().collect();
    if parts.len() == 6 && parts[5].eq_ignore_ascii_case("GMT") {
        let day: u32 = parts[1].parse().ok()?;
        let month = parse_month_abbr(parts[2])?;
        let year: i64 = parts[3].parse().ok()?;
        let (hour, min, sec) = parse_hms(parts[4])?;
        return civil_to_unix_secs(year, month, day, hour, min, sec);
    }
    if parts.len() == 4 && parts[3].eq_ignore_ascii_case("GMT") {
        let dmy: Vec<&str> = parts[1].split('-').collect();
        if dmy.len() == 3 {
            let day: u32 = dmy[0].parse().ok()?;
            let month = parse_month_abbr(dmy[1])?;
            let yy: i64 = dmy[2].parse().ok()?;
            let year = if yy >= 70 { 1900 + yy } else { 2000 + yy };
            let (hour, min, sec) = parse_hms(parts[2])?;
            return civil_to_unix_secs(year, month, day, hour, min, sec);
        }
    }
    if parts.len() == 5 {
        let month = parse_month_abbr(parts[1])?;
        let day: u32 = parts[2].parse().ok()?;
        let (hour, min, sec) = parse_hms(parts[3])?;
        let year: i64 = parts[4].parse().ok()?;
        return civil_to_unix_secs(year, month, day, hour, min, sec);
    }
    None
}

fn parse_month_abbr(m: &str) -> Option<u32> {
    match m.to_ascii_lowercase().as_str() {
        "jan" => Some(1),
        "feb" => Some(2),
        "mar" => Some(3),
        "apr" => Some(4),
        "may" => Some(5),
        "jun" => Some(6),
        "jul" => Some(7),
        "aug" => Some(8),
        "sep" => Some(9),
        "oct" => Some(10),
        "nov" => Some(11),
        "dec" => Some(12),
        _ => None,
    }
}

fn parse_hms(s: &str) -> Option<(u32, u32, u32)> {
    let mut it = s.split(':');
    let h: u32 = it.next()?.parse().ok()?;
    let m: u32 = it.next()?.parse().ok()?;
    let sec: u32 = it.next()?.parse().ok()?;
    if it.next().is_some() || h > 23 || m > 59 || sec > 60 {
        return None;
    }
    Some((h, m, sec.min(59)))
}

fn civil_to_unix_secs(
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    min: u32,
    sec: u32,
) -> Option<u64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || year < 1970 {
        return None;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days_since_epoch = era * 146_097 + (doe as i64) - 719_468;
    if days_since_epoch < 0 {
        return None;
    }
    let secs = (days_since_epoch as u64)
        .checked_mul(86_400)?
        .checked_add(u64::from(hour) * 3600 + u64::from(min) * 60 + u64::from(sec))?;
    Some(secs)
}

#[must_use]
pub fn is_retryable_http_status(status: u16, body: &str) -> bool {
    match status {
        408 | 425 | 429 | 500 | 502 | 503 | 504 => true,
        403 => body.contains("rateLimitExceeded") || body.contains("userRateLimitExceeded"),
        _ => false,
    }
}

#[must_use]
pub fn is_socket_reset_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("connection reset")
        || lower.contains("broken pipe")
        || lower.contains("unexpected eof")
        || lower.contains("connection aborted")
        || lower.contains("stale keep-alive")
}

pub fn cooperative_sleep(total_ms: u64, cancel: &CloudCancellationToken) -> Result<(), CloudError> {
    if cancel.is_cancelled() {
        return Err(CloudError::Cancelled);
    }
    if total_ms == 0 {
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_millis(total_ms);
    loop {
        if cancel.is_cancelled() {
            return Err(CloudError::Cancelled);
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(());
        }
        let remaining = deadline.saturating_duration_since(now);
        let step = remaining.min(Duration::from_millis(COOPERATIVE_SLEEP_QUANTUM_MS));
        std::thread::sleep(step);
    }
}

fn full_jitter_delay_ms(cap_ms: u64) -> u64 {
    if cap_ms <= 1 {
        return cap_ms;
    }
    let mut x = JITTER_COUNTER.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    let rand = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
    (rand % cap_ms).max(1)
}

struct TokenState {
    access_token: ZeroizingString,
    refresh_token: Option<ZeroizingString>,
    generation: u64,
}

pub struct AccountTokenCoordinator {
    account_id: String,
    provider: CloudProviderKind,
    client_id: String,
    token_endpoint: String,
    secret_store: Arc<dyn SecretStore>,
    state: Mutex<TokenState>,
}

impl AccountTokenCoordinator {
    #[must_use]
    pub fn new(
        account_id: impl Into<String>,
        provider: CloudProviderKind,
        client_id: impl Into<String>,
        initial_access_token: ZeroizingString,
        initial_refresh_token: Option<ZeroizingString>,
        secret_store: Arc<dyn SecretStore>,
    ) -> Self {
        Self::with_token_endpoint(
            account_id,
            provider,
            client_id,
            provider.oauth_token_endpoint(),
            initial_access_token,
            initial_refresh_token,
            secret_store,
        )
    }

    #[must_use]
    pub fn with_token_endpoint(
        account_id: impl Into<String>,
        provider: CloudProviderKind,
        client_id: impl Into<String>,
        token_endpoint: impl Into<String>,
        initial_access_token: ZeroizingString,
        initial_refresh_token: Option<ZeroizingString>,
        secret_store: Arc<dyn SecretStore>,
    ) -> Self {
        Self {
            account_id: account_id.into(),
            provider,
            client_id: client_id.into(),
            token_endpoint: token_endpoint.into(),
            secret_store,
            state: Mutex::new(TokenState {
                access_token: initial_access_token,
                refresh_token: initial_refresh_token,
                generation: 1,
            }),
        }
    }

    #[must_use]
    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    #[must_use]
    pub const fn provider(&self) -> CloudProviderKind {
        self.provider
    }

    #[must_use]
    pub fn current_access_token(&self) -> (ZeroizingString, u64) {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (guard.access_token.clone(), guard.generation)
    }

    pub fn refresh_if_stale<C: CloudHttpClient + ?Sized>(
        &self,
        http: &C,
        failed_generation: u64,
    ) -> Result<ZeroizingString, CloudError> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        if guard.generation > failed_generation {
            return Ok(guard.access_token.clone());
        }

        let refresh_tok = guard.refresh_token.clone().ok_or_else(|| {
            CloudError::AuthExpiredOrRevoked(
                "no refresh_token available for automatic renewal".to_string(),
            )
        })?;

        let refreshed = refresh_access_token(
            http,
            &self.token_endpoint,
            &self.client_id,
            &refresh_tok,
        )?;

        guard.access_token = refreshed.access_token.clone();
        if let Some(new_rt) = refreshed.refresh_token {
            guard.refresh_token = Some(new_rt);
        }
        guard.generation = guard.generation.saturating_add(1);

        let persisted = serde_json::json!({
            "access_token": guard.access_token.as_str(),
            "refresh_token": guard.refresh_token.as_ref().map(ZeroizingString::as_str),
        })
        .to_string();
        let _ = self.secret_store.save_token(&self.account_id, &persisted);

        Ok(guard.access_token.clone())
    }
}

type SleepHook = Arc<dyn Fn(u64, &CloudCancellationToken) -> Result<(), CloudError> + Send + Sync>;
type ClockHook = Arc<dyn Fn() -> u64 + Send + Sync>;

pub struct ResilientCloudClient<C: CloudHttpClient> {
    inner: C,
    policy: RetryPolicy,
    cancel: CloudCancellationToken,
    token_coordinator: Option<Arc<AccountTokenCoordinator>>,
    sleep_hook: SleepHook,
    clock_hook: ClockHook,
    last_history: Mutex<Vec<RetryAttemptRecord>>,
}

impl<C: CloudHttpClient> ResilientCloudClient<C> {
    #[must_use]
    pub fn new(inner: C) -> Self {
        Self {
            inner,
            policy: RetryPolicy::default(),
            cancel: CloudCancellationToken::new(),
            token_coordinator: None,
            sleep_hook: Arc::new(cooperative_sleep),
            clock_hook: Arc::new(current_unix_secs),
            last_history: Mutex::new(Vec::new()),
        }
    }

    #[must_use]
    pub fn with_policy(mut self, policy: RetryPolicy) -> Self {
        self.policy = policy;
        self
    }

    #[must_use]
    pub fn with_cancel(mut self, cancel: CloudCancellationToken) -> Self {
        self.cancel = cancel;
        self
    }

    #[must_use]
    pub fn with_token_coordinator(mut self, coordinator: Arc<AccountTokenCoordinator>) -> Self {
        self.token_coordinator = Some(coordinator);
        self
    }

    #[must_use]
    pub fn with_sleep_hook<F>(mut self, f: F) -> Self
    where
        F: Fn(u64, &CloudCancellationToken) -> Result<(), CloudError> + Send + Sync + 'static,
    {
        self.sleep_hook = Arc::new(f);
        self
    }

    #[must_use]
    pub fn with_clock_hook<F>(mut self, f: F) -> Self
    where
        F: Fn() -> u64 + Send + Sync + 'static,
    {
        self.clock_hook = Arc::new(f);
        self
    }

    #[must_use]
    pub fn inner(&self) -> &C {
        &self.inner
    }

    #[must_use]
    pub fn last_retry_history(&self) -> Vec<RetryAttemptRecord> {
        self.last_history
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn record_history(&self, history: Vec<RetryAttemptRecord>) {
        *self
            .last_history
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = history;
    }

    fn execute_request<F>(
        &self,
        headers: &[(&str, &str)],
        mut call: F,
    ) -> Result<HttpResponse, CloudError>
    where
        F: FnMut(&C, &[(&str, &str)]) -> Result<HttpResponse, CloudError>,
    {
        let mut attempt: u32 = 0;
        let mut used_fast_retry = false;
        let mut refreshed_once = false;
        let mut history: Vec<RetryAttemptRecord> = Vec::new();

        loop {
            if self.cancel.is_cancelled() {
                self.record_history(history);
                return Err(CloudError::Cancelled);
            }

            let token_snapshot = self
                .token_coordinator
                .as_ref()
                .map(|coord| coord.current_access_token());
            let auth_header_value = token_snapshot
                .as_ref()
                .map(|(tok, _)| format!("Bearer {}", tok.as_str()));

            let effective_headers: Vec<(&str, &str)> = if let Some(ref auth_val) = auth_header_value
            {
                let mut merged: Vec<(&str, &str)> = headers
                    .iter()
                    .copied()
                    .filter(|(k, _)| !k.eq_ignore_ascii_case("authorization"))
                    .collect();
                merged.push(("Authorization", auth_val.as_str()));
                merged
            } else {
                headers.to_vec()
            };

            let started = Instant::now();
            let outcome = call(&self.inner, &effective_headers);
            let elapsed_ms = started.elapsed().as_millis() as u64;

            match outcome {
                Ok(resp) => {
                    if resp.status == 401 && !refreshed_once {
                        if let (Some(coord), Some((_, failed_gen))) =
                            (&self.token_coordinator, &token_snapshot)
                        {
                            refreshed_once = true;
                            match coord.refresh_if_stale(&self.inner, *failed_gen) {
                                Ok(_) => {
                                    history.push(RetryAttemptRecord {
                                        attempt_index: (attempt + 1).min(u32::from(u8::MAX)) as u8,
                                        delay_waited_ms: 0,
                                        elapsed_attempt_ms: elapsed_ms,
                                        action_taken: "single-flight oauth token refresh"
                                            .to_string(),
                                        observed_code: Some(PlatformErrorCode::Http {
                                            status: 401,
                                            provider_code: Some("unauthorized".to_string()),
                                            request_id: None,
                                        }),
                                    });
                                    continue;
                                }
                                Err(refresh_err) => {
                                    history.push(RetryAttemptRecord {
                                        attempt_index: (attempt + 1).min(u32::from(u8::MAX)) as u8,
                                        delay_waited_ms: 0,
                                        elapsed_attempt_ms: elapsed_ms,
                                        action_taken: "oauth token refresh failed".to_string(),
                                        observed_code: Some(PlatformErrorCode::Http {
                                            status: 401,
                                            provider_code: Some("refresh_failed".to_string()),
                                            request_id: None,
                                        }),
                                    });
                                    self.record_history(history);
                                    return Err(refresh_err);
                                }
                            }
                        }
                    }

                    if is_retryable_http_status(resp.status, &resp.body)
                        && attempt < self.policy.max_retries
                    {
                        let now_secs = (self.clock_hook)();
                        let delay_ms = if let Some(ra_ms) =
                            parse_retry_after_ms(&resp.headers, now_secs)
                        {
                            ra_ms.min(self.policy.max_retry_after_ms)
                        } else {
                            let mult = 1u64.checked_shl(attempt).unwrap_or(u64::MAX);
                            let cap = self
                                .policy
                                .base_delay_ms
                                .saturating_mul(mult)
                                .min(self.policy.max_delay_ms);
                            full_jitter_delay_ms(cap)
                        };

                        history.push(RetryAttemptRecord {
                            attempt_index: (attempt + 1).min(u32::from(u8::MAX)) as u8,
                            delay_waited_ms: delay_ms,
                            elapsed_attempt_ms: elapsed_ms,
                            action_taken: format!("retryable HTTP {}", resp.status),
                            observed_code: Some(PlatformErrorCode::Http {
                                status: resp.status,
                                provider_code: None,
                                request_id: None,
                            }),
                        });

                        if let Err(cancel_err) = (self.sleep_hook)(delay_ms, &self.cancel) {
                            self.record_history(history);
                            return Err(cancel_err);
                        }
                        attempt += 1;
                        continue;
                    }

                    self.record_history(history);
                    return Ok(resp);
                }
                Err(CloudError::Network(msg)) => {
                    if self.policy.fast_retry_on_socket_reset
                        && !used_fast_retry
                        && is_socket_reset_error(&msg)
                    {
                        used_fast_retry = true;
                        history.push(RetryAttemptRecord {
                            attempt_index: (attempt + 1).min(u32::from(u8::MAX)) as u8,
                            delay_waited_ms: 0,
                            elapsed_attempt_ms: elapsed_ms,
                            action_taken: "0ms fast-retry on socket reset".to_string(),
                            observed_code: None,
                        });
                        continue;
                    }

                    if attempt >= self.policy.max_retries {
                        self.record_history(history);
                        return Err(CloudError::Network(msg));
                    }

                    let mult = 1u64.checked_shl(attempt).unwrap_or(u64::MAX);
                    let cap = self
                        .policy
                        .base_delay_ms
                        .saturating_mul(mult)
                        .min(self.policy.max_delay_ms);
                    let delay_ms = full_jitter_delay_ms(cap);

                    history.push(RetryAttemptRecord {
                        attempt_index: (attempt + 1).min(u32::from(u8::MAX)) as u8,
                        delay_waited_ms: delay_ms,
                        elapsed_attempt_ms: elapsed_ms,
                        action_taken: "network backoff retry".to_string(),
                        observed_code: None,
                    });

                    if let Err(cancel_err) = (self.sleep_hook)(delay_ms, &self.cancel) {
                        self.record_history(history);
                        return Err(cancel_err);
                    }
                    attempt += 1;
                }
                Err(other) => {
                    self.record_history(history);
                    return Err(other);
                }
            }
        }
    }
}

impl<C: CloudHttpClient> CloudHttpClient for ResilientCloudClient<C> {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, CloudError> {
        self.execute_request(headers, |inner, hdrs| inner.get(url, hdrs))
    }

    fn post_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<HttpResponse, CloudError> {
        self.execute_request(headers, |inner, hdrs| inner.post_json(url, hdrs, body))
    }

    fn delete(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, CloudError> {
        self.execute_request(headers, |inner, hdrs| inner.delete(url, hdrs))
    }

    fn patch_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<HttpResponse, CloudError> {
        self.execute_request(headers, |inner, hdrs| inner.patch_json(url, hdrs, body))
    }

    fn put_bytes(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HttpResponse, CloudError> {
        self.execute_request(headers, |inner, hdrs| inner.put_bytes(url, hdrs, body))
    }

    fn post_bytes(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HttpResponse, CloudError> {
        self.execute_request(headers, |inner, hdrs| inner.post_bytes(url, hdrs, body))
    }

    fn post_form(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        form_body: &str,
    ) -> Result<HttpResponse, CloudError> {
        self.execute_request(headers, |inner, hdrs| inner.post_form(url, hdrs, form_body))
    }
}

pub fn execute_with_retry<T, F, S>(
    policy: &RetryPolicy,
    mut op: F,
    mut sleep_fn: S,
) -> Result<T, CloudError>
where
    F: FnMut() -> Result<T, CloudError>,
    S: FnMut(u64),
{
    let mut attempt: u32 = 0;
    loop {
        match op() {
            Ok(val) => return Ok(val),
            Err(err) => {
                if attempt >= policy.max_retries {
                    return Err(err);
                }
                let delay_ms = match &err {
                    CloudError::RateLimited { retry_after_secs } => retry_after_secs
                        .saturating_mul(1000)
                        .min(policy.max_retry_after_ms),
                    CloudError::Network(_) => {
                        let mult = 1u64.checked_shl(attempt).unwrap_or(u64::MAX);
                        policy
                            .base_delay_ms
                            .saturating_mul(mult)
                            .min(policy.max_delay_ms)
                    }
                    _ => return Err(err),
                };
                sleep_fn(delay_ms);
                attempt += 1;
            }
        }
    }
}


