//! Retry policy respecting HTTP `429 Retry-After` and capped exponential backoff.

use crate::traits::CloudError;

/// Configuration for [`execute_with_retry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    pub max_retries: u32,
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 3,
            base_delay_ms: 250,
            max_delay_ms: 10_000,
        }
    }
}

/// Parses an HTTP `Retry-After` header (case-insensitive) as integer seconds.
#[must_use]
pub fn parse_retry_after(headers: &[(String, String)]) -> Option<u64> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("retry-after"))
        .and_then(|(_, v)| v.trim().parse::<u64>().ok())
}

/// Executes `op` up to `policy.max_retries + 1` times, invoking `sleep_fn(delay_ms)`
/// between retryable failures.
///
/// - [`CloudError::RateLimited`] waits `retry_after_secs * 1000` (capped at `max_delay_ms`).
/// - [`CloudError::Network`] waits `base_delay_ms * 2^attempt` (capped at `max_delay_ms`).
/// - All other error variants fail immediately without retrying.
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
                        .min(policy.max_delay_ms),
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


