//! Shared synchronous HTTP client foundation for literature DB APIs
//! (Phase 4) and LLM APIs (Phase 5).
//!
//! Uses `reqwest::blocking` with `rustls-tls` (no OpenSSL dependency on Windows).
//! API keys are resolved via explicit arg -> custom env var -> fallback env var
//! and are NEVER logged or included in error messages.

use std::thread;
use std::time::Duration;

use reqwest::blocking::{Client, Response};
use reqwest::header::{HeaderMap, HeaderValue, USER_AGENT};
use reqwest::StatusCode;

pub const DEFAULT_USER_AGENT: &str = "PeerReviewAssistant/0.1";

#[derive(Debug)]
pub enum HttpError {
    Status { code: u16, message: String },
    Network(String),
    Decode(String),
    ClientBuild(String),
}

impl HttpError {
    pub fn code_str(&self) -> serde_json::Value {
        match self {
            HttpError::Status { code, .. } => serde_json::json!(code),
            HttpError::Network(_) => serde_json::json!("network"),
            HttpError::Decode(_) => serde_json::json!("decode"),
            HttpError::ClientBuild(_) => serde_json::json!("client_build"),
        }
    }

    pub fn message(&self) -> &str {
        match self {
            HttpError::Status { message, .. } => message,
            HttpError::Network(m) => m,
            HttpError::Decode(m) => m,
            HttpError::ClientBuild(m) => m,
        }
    }
}

/// Resolve an API key or credential without ever logging its value.
/// Priority: explicit arg -> `env_var_name` -> `default_env_name`.
pub fn resolve_secret(
    explicit: Option<&str>,
    env_var_name: Option<&str>,
    default_env_name: Option<&str>,
) -> Option<String> {
    if let Some(val) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(val.to_string());
    }
    if let Some(var) = env_var_name.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    if let Some(var) = default_env_name.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Build a blocking HTTP client with the given timeout and default User-Agent.
pub fn build_client(timeout_secs: u64) -> Result<Client, HttpError> {
    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_static(DEFAULT_USER_AGENT));
    Client::builder()
        .default_headers(headers)
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| HttpError::ClientBuild(e.to_string()))
}

/// Execute a GET request with optional extra headers and simple backoff retry
/// on transient HTTP 429 / 5xx responses.
pub fn get_text_with_retry(
    client: &Client,
    url: &str,
    query: &[(&str, &str)],
    headers: Option<HeaderMap>,
    max_retries: usize,
) -> Result<String, HttpError> {
    let mut attempt = 0usize;
    loop {
        let mut req = client.get(url);
        if !query.is_empty() {
            req = req.query(query);
        }
        if let Some(ref hdrs) = headers {
            req = req.headers(hdrs.clone());
        }

        match req.send() {
            Ok(resp) => {
                let status = resp.status();
                if status.is_success() {
                    return read_text(resp);
                }
                let code = status.as_u16();
                let should_retry = attempt < max_retries
                    && (status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error());
                if should_retry {
                    let wait_ms = 500u64 * (1u64 << attempt.min(3));
                    thread::sleep(Duration::from_millis(wait_ms));
                    attempt += 1;
                    continue;
                }
                let reason = status.canonical_reason().unwrap_or("HTTP error");
                return Err(HttpError::Status {
                    code,
                    message: format!("HTTP {} {}", code, reason),
                });
            }
            Err(e) => {
                let retryable = e.is_timeout() || e.is_connect();
                // Sanitize URL from reqwest error display so query api_key is never leaked
                let sanitized = e.without_url().to_string();
                if attempt < max_retries && retryable {
                    let wait_ms = 500u64 * (1u64 << attempt.min(3));
                    thread::sleep(Duration::from_millis(wait_ms));
                    attempt += 1;
                    continue;
                }
                return Err(HttpError::Network(sanitized));
            }
        }
    }
}

fn read_text(resp: Response) -> Result<String, HttpError> {
    resp.text().map_err(|e| HttpError::Decode(e.without_url().to_string()))
}

pub fn friendly_http_error(api_name: &str, code: u16) -> String {
    match code {
        401 => format!("{} returned 401 Unauthorized. Check your API key.", api_name),
        403 => format!(
            "{} returned 403 Forbidden. Check your API key permissions.",
            api_name
        ),
        429 => format!(
            "{} returned 429 Too Many Requests. An API key may help increase the rate limit.",
            api_name
        ),
        _ => format!("{} returned HTTP {}.", api_name, code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_secret_priority() {
        let var_name = "PRA_TEST_SECRET_PRIORITY_12345";
        std::env::set_var(var_name, "from_env");
        assert_eq!(
            resolve_secret(Some("explicit"), Some(var_name), None).as_deref(),
            Some("explicit")
        );
        assert_eq!(
            resolve_secret(None, Some(var_name), None).as_deref(),
            Some("from_env")
        );
        assert_eq!(
            resolve_secret(Some("   "), None, Some(var_name)).as_deref(),
            Some("from_env")
        );
        std::env::remove_var(var_name);
        assert_eq!(resolve_secret(None, Some(var_name), None), None);
    }

    #[test]
    fn test_friendly_http_error_messages() {
        assert!(friendly_http_error("PubMed API", 401).contains("401 Unauthorized"));
        assert!(friendly_http_error("PubMed API", 403).contains("403 Forbidden"));
        assert!(friendly_http_error("PubMed API", 429).contains("429 Too Many Requests"));
        assert!(friendly_http_error("PubMed API", 500).contains("HTTP 500"));
    }
}
