//! Shared OpenAI-compatible LLM client (`llm/__init__.py`).
//!
//! Supports any OpenAI-compatible `/chat/completions` endpoint (OpenAI, Anthropic proxy,
//! DeepSeek, OpenRouter, Moonshot/Kimi, Ollama, etc.) including:
//! - Single-line header/field sanitization
//! - Provider-specific temperature normalization (Kimi / Moonshot -> 1.0)
//! - Optional `thinking: {"type": "enabled"}` toggle and `reasoning_content` extraction
//! - Secret-safe error reporting (never embeds API keys in errors or logs)
//! - Token usage logging (`logs/llm_calls.log`) and failed response capture (`logs/failed_responses/`)

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use chrono::{FixedOffset, Utc};
use reqwest::blocking::Client;
use serde_json::{json, Value};

use crate::http_client::resolve_secret;

fn jst_now() -> chrono::DateTime<FixedOffset> {
    let offset = FixedOffset::east_opt(9 * 3600).unwrap();
    Utc::now().with_timezone(&offset)
}

pub fn sanitize_single_line(value: &str) -> String {
    value
        .trim()
        .chars()
        .filter(|c| *c >= ' ' && *c != '\r' && *c != '\n' && *c != '\t')
        .collect()
}

pub fn sanitize_filename_segment(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct LlmProvider {
    pub name: String,
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
}

impl LlmProvider {
    pub fn new(name: &str, provider: &str, base_url: &str, model: &str, api_key: &str) -> Self {
        Self {
            name: sanitize_single_line(name),
            provider: sanitize_single_line(provider),
            base_url: sanitize_single_line(base_url).trim_end_matches('/').to_string(),
            model: sanitize_single_line(model),
            api_key: api_key.to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct LlmResponse {
    pub ok: bool,
    pub content: Option<String>,
    pub model: Option<String>,
    pub usage: Option<Value>,
    pub error: Option<String>,
    pub latency_ms: u64,
    pub reasoning_content: Option<String>,
}

/// Normalize temperature for providers with strict requirements (Kimi / Moonshot -> 1.0).
pub fn normalize_temperature(provider: &str, base_url: &str, model: &str, temperature: f64) -> f64 {
    let p = provider.to_lowercase();
    let b = base_url.to_lowercase();
    let m = model.to_lowercase();
    if p.contains("moonshot") || b.contains("moonshot.ai") || m.contains("kimi") {
        1.0
    } else {
        temperature
    }
}

/// Resolve LLM API key with priority:
/// 1. explicit `--api-key`
/// 2. `--api-key-env` environment variable
/// 3. `PRA_LLM_KEY_<SLOT>` environment variable
pub fn resolve_llm_api_key(
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    slot: &str,
) -> Option<String> {
    let default_env = format!("PRA_LLM_KEY_{}", slot.to_uppercase());
    resolve_secret(api_key, api_key_env, Some(&default_env))
}

/// Build the JSON request body for `/chat/completions`.
pub fn build_chat_body(
    provider: &LlmProvider,
    messages: &[Value],
    max_tokens: u64,
    temperature: Option<f64>,
    thinking_enabled: bool,
) -> Value {
    let mut body = json!({
        "model": provider.model,
        "messages": messages,
        "max_tokens": max_tokens,
    });
    if let Some(temp) = temperature {
        let norm = normalize_temperature(&provider.provider, &provider.base_url, &provider.model, temp);
        body["temperature"] = json!(norm);
    }
    if thinking_enabled {
        body["thinking"] = json!({"type": "enabled"});
    }
    body
}

/// Send an OpenAI-compatible chat completion request.
pub fn chat_completion(
    provider: &LlmProvider,
    messages: &[Value],
    max_tokens: u64,
    temperature: Option<f64>,
    timeout_seconds: u64,
    thinking_enabled: bool,
) -> LlmResponse {
    let base = provider.base_url.trim();
    if base.is_empty() || (!base.starts_with("http://") && !base.starts_with("https://")) {
        return LlmResponse {
            ok: false,
            content: None,
            model: None,
            usage: None,
            error: Some(
                "Invalid base_url. Must be a full URL starting with http:// or https://."
                    .to_string(),
            ),
            latency_ms: 0,
            reasoning_content: None,
        };
    }

    let url = format!("{}/chat/completions", base);
    let body = build_chat_body(provider, messages, max_tokens, temperature, thinking_enabled);

    let client = match Client::builder()
        .timeout(Duration::from_secs(timeout_seconds))
        .user_agent("PeerReviewAssistant/0.1")
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return LlmResponse {
                ok: false,
                content: None,
                model: None,
                usage: None,
                error: Some(format!("HTTP client init failed: {}", e.without_url())),
                latency_ms: 0,
                reasoning_content: None,
            };
        }
    };

    let t0 = Instant::now();
    let resp = match client
        .post(&url)
        .bearer_auth(&provider.api_key)
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
    {
        Ok(r) => r,
        Err(e) => {
            let latency_ms = t0.elapsed().as_millis() as u64;
            let detail = e.without_url().to_string();
            return LlmResponse {
                ok: false,
                content: None,
                model: None,
                usage: None,
                error: Some(format!(
                    "Connection failed (timeout={}s): {}",
                    timeout_seconds, detail
                )),
                latency_ms,
                reasoning_content: None,
            };
        }
    };

    let status = resp.status().as_u16();
    let resp_body = match resp.text() {
        Ok(t) => t,
        Err(e) => {
            let latency_ms = t0.elapsed().as_millis() as u64;
            return LlmResponse {
                ok: false,
                content: None,
                model: None,
                usage: None,
                error: Some(format!("HTTP {}: failed to read response body ({})", status, e.without_url())),
                latency_ms,
                reasoning_content: None,
            };
        }
    };
    let latency_ms = t0.elapsed().as_millis() as u64;

    if resp_body.is_empty() {
        return LlmResponse {
            ok: false,
            content: None,
            model: None,
            usage: None,
            error: Some(format!("HTTP {}: empty response", status)),
            latency_ms,
            reasoning_content: None,
        };
    }

    let data: Value = match serde_json::from_str(&resp_body) {
        Ok(v) => v,
        Err(_) => {
            return LlmResponse {
                ok: false,
                content: None,
                model: None,
                usage: None,
                error: Some("Invalid JSON in response".to_string()),
                latency_ms,
                reasoning_content: None,
            };
        }
    };

    if status == 401 || status == 403 {
        return LlmResponse {
            ok: false,
            content: None,
            model: None,
            usage: None,
            error: Some("Authentication failed. Check your API key.".to_string()),
            latency_ms,
            reasoning_content: None,
        };
    }

    if status != 200 {
        let error_msg = data
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(|v| v.as_str())
            .map(String::from)
            .unwrap_or_else(|| format!("HTTP {}", status));
        return LlmResponse {
            ok: false,
            content: None,
            model: None,
            usage: None,
            error: Some(error_msg),
            latency_ms,
            reasoning_content: None,
        };
    }

    let choices = data.get("choices").and_then(|v| v.as_array());
    let Some(first_choice) = choices.and_then(|c| c.first()) else {
        return LlmResponse {
            ok: false,
            content: None,
            model: data.get("model").and_then(|v| v.as_str()).map(String::from),
            usage: data.get("usage").cloned(),
            error: Some("No choices in response".to_string()),
            latency_ms,
            reasoning_content: None,
        };
    };

    let message = first_choice.get("message").unwrap_or(&Value::Null);
    let content = message
        .get("content")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let reasoning_content = message
        .get("reasoning_content")
        .and_then(|v| v.as_str())
        .map(String::from);

    LlmResponse {
        ok: true,
        content: Some(content),
        model: data.get("model").and_then(|v| v.as_str()).map(String::from),
        usage: data.get("usage").cloned(),
        error: None,
        latency_ms,
        reasoning_content,
    }
}

/// Test connection to an LLM endpoint with a minimal `"Hello"` ping.
pub fn test_connection(
    provider: &LlmProvider,
    thinking_enabled: bool,
    temperature: Option<f64>,
) -> Value {
    let messages = vec![json!({"role": "user", "content": "Hello"})];
    let res = chat_completion(provider, &messages, 50, temperature, 30, thinking_enabled);
    let sample = res
        .content
        .as_deref()
        .map(|s| s.chars().take(200).collect::<String>());
    json!({
        "ok": res.ok,
        "model": res.model,
        "response_sample": sample,
        "latency_ms": res.latency_ms,
        "error": res.error,
        "reasoning_content": res.reasoning_content,
    })
}

/// Append a timestamped entry to `logs/llm_calls.log`. Never logs API keys.
#[allow(clippy::too_many_arguments)]
pub fn log_llm_call(
    project_dir: &Path,
    task: &str,
    slot: &str,
    check_name: &str,
    model: &str,
    key_info: &str,
    success: bool,
    error: Option<&str>,
    latency_ms: Option<u64>,
    usage: Option<&Value>,
) {
    let log_dir = project_dir.join("logs");
    if fs::create_dir_all(&log_dir).is_err() {
        return;
    }
    let log_path = log_dir.join("llm_calls.log");
    let now = jst_now().to_rfc3339();
    let status = if success {
        "ok".to_string()
    } else {
        format!("failed: {}", error.unwrap_or("unknown"))
    };
    let usage_str = if let Some(u) = usage {
        let p = u.get("prompt_tokens").map(|v| v.to_string()).unwrap_or_else(|| "?".into());
        let c = u.get("completion_tokens").map(|v| v.to_string()).unwrap_or_else(|| "?".into());
        let t = u.get("total_tokens").map(|v| v.to_string()).unwrap_or_else(|| "?".into());
        format!(" prompt_tokens={} completion_tokens={} total_tokens={}", p, c, t)
    } else {
        String::new()
    };
    let latency_str = latency_ms.map(|ms| format!(" latency={}ms", ms)).unwrap_or_default();
    let line = format!(
        "[{}] {} slot={} check={} model={} {} {}{}{}\n",
        now, task, slot, check_name, model, key_info, status, latency_str, usage_str
    );
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Save raw LLM response to `logs/failed_responses/` when JSON parsing fails.
pub fn save_failed_response(
    project_dir: &Path,
    check_name: &str,
    slot: &str,
    model: &str,
    raw_content: &str,
    usage: Option<&Value>,
) -> Option<String> {
    let out_dir = project_dir.join("logs").join("failed_responses");
    fs::create_dir_all(&out_dir).ok()?;
    let now = jst_now();
    let ts = now.format("%Y%m%d_%H%M%S").to_string();
    let filename = format!(
        "failed_{}_{}_{}_{}.txt",
        sanitize_filename_segment(check_name),
        sanitize_filename_segment(slot),
        sanitize_filename_segment(model),
        ts
    );
    let out_path = out_dir.join(&filename);
    let mut text = format!(
        "# Failed JSON parse — {} / {} / {}\n# Timestamp: {}\n",
        check_name,
        slot,
        model,
        now.to_rfc3339()
    );
    if let Some(u) = usage {
        let p = u.get("prompt_tokens").map(|v| v.to_string()).unwrap_or_else(|| "?".into());
        let c = u.get("completion_tokens").map(|v| v.to_string()).unwrap_or_else(|| "?".into());
        let t = u.get("total_tokens").map(|v| v.to_string()).unwrap_or_else(|| "?".into());
        text.push_str(&format!("# Usage: prompt={} completion={} total={}\n", p, c, t));
    }
    text.push_str(&format!(
        "# Raw content length: {} chars\n# {}\n\n",
        raw_content.chars().count(),
        "=".repeat(60)
    ));
    if raw_content.is_empty() {
        text.push_str("(empty)");
    } else {
        text.push_str(raw_content);
    }
    fs::write(&out_path, text).ok()?;
    println!(
        "{}",
        json!({
            "event": "log",
            "message": format!("  [debug] saved raw response → logs/failed_responses/{}", filename)
        })
    );
    Some(filename)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitize_and_normalize_temperature() {
        let prov = LlmProvider::new(
            " reviewer1\n",
            "moonshot\t",
            "https://api.moonshot.ai/v1/",
            "kimi-k2.6\r\n",
            "secret-key",
        );
        assert_eq!(prov.name, "reviewer1");
        assert_eq!(prov.base_url, "https://api.moonshot.ai/v1");
        assert_eq!(prov.model, "kimi-k2.6");
        assert_eq!(normalize_temperature("moonshot", "", "", 0.2), 1.0);
        assert_eq!(normalize_temperature("openai", "https://api.moonshot.ai/v1", "gpt-4o", 0.3), 1.0);
        assert_eq!(normalize_temperature("openai", "https://api.openai.com/v1", "kimi-k2", 0.3), 1.0);
        assert_eq!(normalize_temperature("openai", "https://api.openai.com/v1", "gpt-4o", 0.3), 0.3);
    }

    #[test]
    fn test_build_chat_body_thinking_and_temp() {
        let prov = LlmProvider::new("s", "moonshot", "https://api.moonshot.ai/v1", "kimi-k2", "k");
        let msgs = vec![json!({"role": "user", "content": "hi"})];
        let body = build_chat_body(&prov, &msgs, 256, Some(0.4), true);
        assert_eq!(body["temperature"], json!(1.0));
        assert_eq!(body["thinking"], json!({"type": "enabled"}));
        assert_eq!(body["max_tokens"], 256);

        let body_no_temp = build_chat_body(&prov, &msgs, 50, None, false);
        assert!(body_no_temp.get("temperature").is_none());
        assert!(body_no_temp.get("thinking").is_none());
    }

    #[test]
    fn test_invalid_base_url_returns_error() {
        let prov = LlmProvider::new("s", "openai", "secret-token@not-a-url", "gpt-4o", "k");
        let res = chat_completion(&prov, &[], 10, None, 5, false);
        assert!(!res.ok);
        let err = res.error.unwrap();
        assert!(err.contains("Invalid base_url"));
        assert!(!err.contains("secret-token"));
    }

    #[test]
    fn test_log_and_save_failed_response() {
        let dir = tempfile::tempdir().unwrap();
        let usage = json!({"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15});
        log_llm_call(
            dir.path(),
            "run-check",
            "reviewer1",
            "structure",
            "gpt-4o",
            "key=env:TEST",
            true,
            None,
            Some(123),
            Some(&usage),
        );
        let log = fs::read_to_string(dir.path().join("logs/llm_calls.log")).unwrap();
        assert!(log.contains("slot=reviewer1 check=structure model=gpt-4o key=env:TEST ok latency=123ms prompt_tokens=10"));

        let fname = save_failed_response(
            dir.path(),
            "structure",
            "reviewer1",
            "org/model:v1",
            "{broken",
            Some(&usage),
        )
        .unwrap();
        assert!(fname.contains("org_model_v1"));
        let saved = fs::read_to_string(dir.path().join("logs/failed_responses").join(fname)).unwrap();
        assert!(saved.contains("{broken"));
    }
}
