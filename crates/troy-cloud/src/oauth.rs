use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

use serde::Deserialize;
use troy_model::sha256_bytes;

use crate::secret_store::{constant_time_str_eq, ZeroizingString};
use crate::traits::{CloudCancellationToken, CloudError, CloudHttpClient, CloudProviderKind};

const MIN_LOOPBACK_STATE_LEN: usize = 16;
const LOOPBACK_POLL_QUANTUM_MS: u64 = 20;
const LOOPBACK_READ_TIMEOUT_SECS: u64 = 5;
const LOOPBACK_MAX_REQUEST_BYTES: usize = 8192;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PkceChallenge {
    pub verifier: ZeroizingString,
    pub challenge: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthTokenResponse {
    pub access_token: ZeroizingString,
    pub refresh_token: Option<ZeroizingString>,
    pub expires_in_secs: Option<u64>,
    pub token_type: Option<String>,
}

#[derive(Deserialize)]
struct RawOAuthTokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
    token_type: Option<String>,
}

#[must_use]
pub fn generate_pkce_from_bytes(random_bytes: &[u8; 32]) -> PkceChallenge {
    let verifier = ZeroizingString::new(base64url_encode(random_bytes));
    let digest = sha256(verifier.as_bytes());
    let challenge = base64url_encode(&digest);
    PkceChallenge {
        verifier,
        challenge,
    }
}

#[must_use]
pub fn build_authorize_url(
    provider: CloudProviderKind,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    pkce: &PkceChallenge,
) -> String {
    let scope = provider.default_scopes().join(" ");
    let mut url = String::with_capacity(288);
    url.push_str(provider.oauth_auth_endpoint());
    url.push_str("?response_type=code");
    url.push_str("&client_id=");
    push_percent_encoded(&mut url, client_id);
    url.push_str("&redirect_uri=");
    push_percent_encoded(&mut url, redirect_uri);
    url.push_str("&scope=");
    push_percent_encoded(&mut url, &scope);
    url.push_str("&state=");
    push_percent_encoded(&mut url, state);
    url.push_str("&code_challenge=");
    push_percent_encoded(&mut url, &pkce.challenge);
    url.push_str("&code_challenge_method=S256");
    match provider {
        CloudProviderKind::GoogleDrive => {
            url.push_str("&access_type=offline&prompt=consent");
        }
        CloudProviderKind::Dropbox => {
            url.push_str("&token_access_type=offline");
        }
        CloudProviderKind::OneDrive | CloudProviderKind::Box => {}
    }
    url
}

pub fn parse_callback_query(url_query: &str, expected_state: &str) -> Result<String, CloudError> {
    if expected_state.is_empty() {
        return Err(CloudError::SecurityViolation(
            "expected OAuth state must not be empty".to_string(),
        ));
    }

    let trimmed = url_query.trim();
    let without_method = trimmed
        .strip_prefix("GET ")
        .or_else(|| trimmed.strip_prefix("POST "))
        .unwrap_or(trimmed);
    let request_target = without_method
        .split_whitespace()
        .next()
        .unwrap_or(without_method);

    let query = match request_target.split_once('?') {
        Some((_, after)) => after,
        None => request_target,
    };
    let query = query.split('#').next().unwrap_or(query);

    let mut code: Option<String> = None;
    let mut state: Option<String> = None;
    let mut error: Option<String> = None;
    let mut error_description: Option<String> = None;

    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_key, raw_val) = pair.split_once('=').unwrap_or((pair, ""));
        let key = percent_decode(raw_key)?;
        let val = percent_decode(raw_val)?;
        match key.as_str() {
            "code" => code = Some(val),
            "state" => state = Some(val),
            "error" => error = Some(val),
            "error_description" => error_description = Some(val),
            _ => {}
        }
    }

    if let Some(err) = error {
        let message = match error_description {
            Some(desc) if !desc.is_empty() => format!("{err}: {desc}"),
            _ => err,
        };
        return Err(CloudError::Api {
            status: 400,
            message,
        });
    }

    match state {
        Some(actual) if constant_time_str_eq(&actual, expected_state) => {}
        Some(_) => {
            return Err(CloudError::SecurityViolation(
                "OAuth CSRF state mismatch".to_string(),
            ));
        }
        None => {
            return Err(CloudError::Parse(
                "missing OAuth state parameter".to_string(),
            ));
        }
    }

    match code {
        Some(c) if !c.is_empty() => Ok(c),
        _ => Err(CloudError::Parse("missing OAuth code parameter".to_string())),
    }
}

pub struct LoopbackOAuthListener {
    listener: TcpListener,
    port: u16,
}

impl LoopbackOAuthListener {
    pub fn bind() -> Result<Self, CloudError> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| CloudError::Network(format!("failed to bind OAuth loopback: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| CloudError::Network(format!("failed to read loopback port: {e}")))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|e| CloudError::Network(format!("failed to configure loopback listener: {e}")))?;
        Ok(Self { listener, port })
    }

    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }

    #[must_use]
    pub fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}/callback", self.port)
    }

    pub fn wait_for_code(
        &self,
        expected_state: &str,
        timeout: Duration,
        cancel: &CloudCancellationToken,
    ) -> Result<String, CloudError> {
        if expected_state.len() < MIN_LOOPBACK_STATE_LEN {
            return Err(CloudError::SecurityViolation(format!(
                "OAuth state must be at least {MIN_LOOPBACK_STATE_LEN} characters"
            )));
        }

        let started = Instant::now();
        let mut stream = loop {
            if cancel.is_cancelled() {
                return Err(CloudError::Cancelled);
            }
            if started.elapsed() >= timeout {
                return Err(CloudError::Network(
                    "OAuth loopback callback timed out".to_string(),
                ));
            }
            match self.listener.accept() {
                Ok((s, _)) => break s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    let remaining = timeout.saturating_sub(started.elapsed());
                    let step = remaining.min(Duration::from_millis(LOOPBACK_POLL_QUANTUM_MS));
                    if !step.is_zero() {
                        std::thread::sleep(step);
                    }
                }
                Err(e) => {
                    return Err(CloudError::Network(format!(
                        "OAuth loopback accept failed: {e}"
                    )));
                }
            }
        };

        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(LOOPBACK_READ_TIMEOUT_SECS)));

        let mut buf = [0u8; LOOPBACK_MAX_REQUEST_BYTES];
        let n = stream
            .read(&mut buf)
            .map_err(|e| CloudError::Network(format!("OAuth loopback read failed: {e}")))?;
        let raw_req = String::from_utf8_lossy(&buf[..n]);
        let request_line = raw_req.lines().next().unwrap_or_default();

        let result = parse_callback_query(request_line, expected_state);
        let (status_line, body) = match &result {
            Ok(_) => (
                "HTTP/1.1 200 OK",
                "<html><body><h3>Authorization complete. You may close this window.</h3></body></html>",
            ),
            Err(_) => (
                "HTTP/1.1 400 Bad Request",
                "<html><body><h3>Authorization failed. Return to Troy Disk Auditor.</h3></body></html>",
            ),
        };
        let response = format!(
            "{status_line}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
        result
    }
}

pub fn exchange_authorization_code<C: CloudHttpClient + ?Sized>(
    client: &C,
    token_endpoint: &str,
    client_id: &str,
    code: &str,
    redirect_uri: &str,
    pkce_verifier: &ZeroizingString,
) -> Result<OAuthTokenResponse, CloudError> {
    let mut form = String::with_capacity(256);
    form.push_str("grant_type=authorization_code&client_id=");
    push_percent_encoded(&mut form, client_id);
    form.push_str("&code=");
    push_percent_encoded(&mut form, code);
    form.push_str("&redirect_uri=");
    push_percent_encoded(&mut form, redirect_uri);
    form.push_str("&code_verifier=");
    push_percent_encoded(&mut form, pkce_verifier.as_str());

    let resp = client.post_form(token_endpoint, &[], &form)?;
    parse_token_response(&resp.body, resp.status)
}

pub fn refresh_access_token<C: CloudHttpClient + ?Sized>(
    client: &C,
    token_endpoint: &str,
    client_id: &str,
    refresh_token: &ZeroizingString,
) -> Result<OAuthTokenResponse, CloudError> {
    let mut form = String::with_capacity(192);
    form.push_str("grant_type=refresh_token&client_id=");
    push_percent_encoded(&mut form, client_id);
    form.push_str("&refresh_token=");
    push_percent_encoded(&mut form, refresh_token.as_str());

    let resp = client.post_form(token_endpoint, &[], &form)?;
    parse_token_response(&resp.body, resp.status)
}

fn parse_token_response(body: &str, status: u16) -> Result<OAuthTokenResponse, CloudError> {
    if !(200..=299).contains(&status) {
        if status == 400 || status == 401 {
            return Err(CloudError::AuthExpiredOrRevoked(format!(
                "token endpoint rejected request with HTTP {status}"
            )));
        }
        return Err(CloudError::Api {
            status,
            message: crate::traits::truncate_sanitized_detail(
                body,
                crate::traits::MAX_ERROR_DETAIL_CHARS,
            ),
        });
    }
    let parsed: RawOAuthTokenResponse = serde_json::from_str(body)
        .map_err(|e| CloudError::Parse(format!("oauth token response: {e}")))?;
    if parsed.access_token.is_empty() {
        return Err(CloudError::Parse(
            "oauth token response missing access_token".to_string(),
        ));
    }
    Ok(OAuthTokenResponse {
        access_token: ZeroizingString::new(parsed.access_token),
        refresh_token: parsed
            .refresh_token
            .filter(|t| !t.is_empty())
            .map(ZeroizingString::new),
        expires_in_secs: parsed.expires_in,
        token_type: parsed.token_type,
    })
}

#[must_use]
pub fn base64url_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let (chunks, remainder) = input.as_chunks::<3>();
    for chunk in chunks {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        out.push(TABLE[(n & 0x3F) as usize] as char);
    }
    match remainder {
        [a] => {
            let n = u32::from(*a) << 16;
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        }
        [a, b] => {
            let n = (u32::from(*a) << 16) | (u32::from(*b) << 8);
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        }
        _ => {}
    }
    out
}

#[must_use]
pub fn sha256(data: &[u8]) -> [u8; 32] {
    sha256_bytes(data)
}

pub(crate) fn push_percent_encoded(out: &mut String, input: &str) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0F) as usize] as char);
        }
    }
}

fn percent_decode(input: &str) -> Result<String, CloudError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                if i + 2 >= bytes.len() {
                    return Err(CloudError::Parse(
                        "truncated percent-escape in OAuth query".to_string(),
                    ));
                }
                let hi = hex_val(bytes[i + 1])?;
                let lo = hex_val(bytes[i + 2])?;
                out.push((hi << 4) | lo);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out)
        .map_err(|e| CloudError::Parse(format!("invalid UTF-8 in OAuth query: {e}")))
}

fn hex_val(b: u8) -> Result<u8, CloudError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(CloudError::Parse(format!(
            "invalid hex digit in percent-escape: {b:?}"
        ))),
    }
}


