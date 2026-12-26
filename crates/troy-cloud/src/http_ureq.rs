use std::io::Read;
use std::time::Duration;

use crate::traits::{CloudError, CloudHttpClient, HttpResponse};

pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
pub const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 10;
pub const DEFAULT_READ_TIMEOUT_SECS: u64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UreqClientConfig {
    pub connect_timeout: Duration,
    pub read_timeout: Duration,
    pub max_response_bytes: usize,
}

impl Default for UreqClientConfig {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS),
            read_timeout: Duration::from_secs(DEFAULT_READ_TIMEOUT_SECS),
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
        }
    }
}

pub struct UreqCloudHttpClient {
    agent: ureq::Agent,
    max_response_bytes: usize,
}

impl Default for UreqCloudHttpClient {
    fn default() -> Self {
        Self::new(UreqClientConfig::default())
    }
}

impl UreqCloudHttpClient {
    #[must_use]
    pub fn new(config: UreqClientConfig) -> Self {
        let agent_config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(config.connect_timeout))
            .timeout_recv_response(Some(config.read_timeout))
            .max_redirects(0)
            .build();
        Self {
            agent: ureq::Agent::new_with_config(agent_config),
            max_response_bytes: config.max_response_bytes,
        }
    }

    fn read_response(
        &self,
        resp: ureq::http::Response<ureq::Body>,
    ) -> Result<HttpResponse, CloudError> {
        let status = resp.status().as_u16();
        let headers: Vec<(String, String)> = resp
            .headers()
            .iter()
            .map(|(k, v)| {
                (
                    k.as_str().to_string(),
                    v.to_str().unwrap_or_default().to_string(),
                )
            })
            .collect();

        let cap_limit = (self.max_response_bytes as u64).saturating_add(1);
        let mut reader = resp.into_body().into_reader().take(cap_limit);
        let mut buf = Vec::new();
        reader
            .read_to_end(&mut buf)
            .map_err(|e| CloudError::Network(format!("response read error: {e}")))?;

        if buf.len() > self.max_response_bytes {
            return Err(CloudError::Network(format!(
                "response body exceeded {} byte limit",
                self.max_response_bytes
            )));
        }

        let body = String::from_utf8(buf)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());

        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

fn classify_ureq_error(err: ureq::Error) -> CloudError {
    match err {
        ureq::Error::Timeout(kind) => {
            CloudError::Network(format!("timeout ({kind:?})"))
        }
        ureq::Error::Io(io_err) => {
            let kind = io_err.kind();
            match kind {
                std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::UnexpectedEof
                | std::io::ErrorKind::ConnectionAborted => {
                    CloudError::Network(format!("connection reset ({kind:?}): {io_err}"))
                }
                _ => CloudError::Network(format!("transport io error ({kind:?}): {io_err}")),
            }
        }
        ureq::Error::ConnectionFailed => {
            CloudError::Network("connection failed".to_string())
        }
        ureq::Error::HostNotFound => {
            CloudError::Network("dns host not found".to_string())
        }
        other => CloudError::Network(format!("http transport error: {other}")),
    }
}

impl CloudHttpClient for UreqCloudHttpClient {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, CloudError> {
        let mut req = self.agent.get(url);
        for &(k, v) in headers {
            req = req.header(k, v);
        }
        let resp = req.call().map_err(classify_ureq_error)?;
        self.read_response(resp)
    }

    fn post_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<HttpResponse, CloudError> {
        let mut req = self.agent.post(url).header("Content-Type", "application/json");
        for &(k, v) in headers {
            req = req.header(k, v);
        }
        let resp = req.send(body).map_err(classify_ureq_error)?;
        self.read_response(resp)
    }

    fn delete(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, CloudError> {
        let mut req = self.agent.delete(url);
        for &(k, v) in headers {
            req = req.header(k, v);
        }
        let resp = req.call().map_err(classify_ureq_error)?;
        self.read_response(resp)
    }

    fn patch_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<HttpResponse, CloudError> {
        let mut req = self
            .agent
            .patch(url)
            .header("Content-Type", "application/json");
        for &(k, v) in headers {
            req = req.header(k, v);
        }
        let resp = req.send(body).map_err(classify_ureq_error)?;
        self.read_response(resp)
    }

    fn put_bytes(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HttpResponse, CloudError> {
        let mut req = self.agent.put(url);
        for &(k, v) in headers {
            req = req.header(k, v);
        }
        let resp = req.send(body).map_err(classify_ureq_error)?;
        self.read_response(resp)
    }

    fn post_bytes(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HttpResponse, CloudError> {
        let mut req = self.agent.post(url);
        for &(k, v) in headers {
            req = req.header(k, v);
        }
        let resp = req.send(body).map_err(classify_ureq_error)?;
        self.read_response(resp)
    }

    fn post_form(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        form_body: &str,
    ) -> Result<HttpResponse, CloudError> {
        let mut req = self
            .agent
            .post(url)
            .header("Content-Type", "application/x-www-form-urlencoded");
        for &(k, v) in headers {
            req = req.header(k, v);
        }
        let resp = req.send(form_body).map_err(classify_ureq_error)?;
        self.read_response(resp)
    }
}


