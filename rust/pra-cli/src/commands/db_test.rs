//! Literature database connection test commands (`test-pubmed`,
//! `test-semantic-scholar`, `test-google-books`, `test-db`).

use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::{json, Value};

use crate::emit;
use crate::http_client::{build_client, friendly_http_error, get_text_with_retry, resolve_secret, HttpError};

pub fn cmd_test_google_books(api_key: Option<&str>, api_key_env: Option<&str>) {
    let resolved_key = resolve_secret(api_key, api_key_env, Some("GOOGLE_BOOKS_API_KEY"));
    println!(
        "{}",
        json!({"event": "progress", "task": "test-google-books", "step": "request", "percent": 30})
    );

    let client = match build_client(15) {
        Ok(c) => c,
        Err(e) => {
            println!(
                "{}",
                json!({"event": "done", "task": "test-google-books", "status": "error", "error_code": "client_build", "message": e.message()})
            );
            return;
        }
    };

    let mut query: Vec<(&str, &str)> = vec![("q", "isbn:9780261103573")];
    if let Some(ref k) = resolved_key {
        query.push(("key", k.as_str()));
    }

    match get_text_with_retry(
        &client,
        "https://www.googleapis.com/books/v1/volumes",
        &query,
        None,
        0,
    ) {
        Ok(body) => match serde_json::from_str::<Value>(&body) {
            Ok(data) => {
                let total = data.get("totalItems").and_then(|v| v.as_u64()).unwrap_or(0);
                println!(
                    "{}",
                    json!({
                        "event": "done",
                        "task": "test-google-books",
                        "status": "ok",
                        "total_items": total,
                        "message": format!("Google Books API connection OK (totalItems={}).", total),
                    })
                );
            }
            Err(e) => {
                println!(
                    "{}",
                    json!({"event": "done", "task": "test-google-books", "status": "error", "error_code": "unknown", "message": format!("Unexpected error: {}", e)})
                );
            }
        },
        Err(HttpError::Status { code, .. }) => {
            println!(
                "{}",
                json!({"event": "done", "task": "test-google-books", "status": "error", "error_code": code, "message": friendly_http_error("Google Books API", code)})
            );
        }
        Err(HttpError::Network(m)) => {
            println!(
                "{}",
                json!({"event": "done", "task": "test-google-books", "status": "error", "error_code": "network", "message": format!("Network error reaching Google Books API: {}", m)})
            );
        }
        Err(e) => {
            println!(
                "{}",
                json!({"event": "done", "task": "test-google-books", "status": "error", "error_code": "unknown", "message": format!("Unexpected error: {}", e.message())})
            );
        }
    }
}

pub fn cmd_test_pubmed(
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    email: Option<&str>,
    email_env: Option<&str>,
    tool: Option<&str>,
) {
    let resolved_key = resolve_secret(api_key, api_key_env, Some("NCBI_API_KEY"));
    let resolved_email = resolve_secret(email, email_env, Some("NCBI_EMAIL"));
    let resolved_tool = tool.map(str::trim).filter(|s| !s.is_empty());

    println!(
        "{}",
        json!({
            "event": "progress",
            "task": "test-pubmed",
            "step": "connect",
            "percent": 30,
            "key_provided": resolved_key.is_some(),
            "email_provided": resolved_email.is_some(),
            "tool_provided": resolved_tool.is_some(),
        })
    );

    let client = match build_client(30) {
        Ok(c) => c,
        Err(e) => {
            println!(
                "{}",
                json!({"event": "done", "task": "test-pubmed", "status": "error", "error_code": "client_build", "message": e.message()})
            );
            return;
        }
    };

    let mut query: Vec<(&str, &str)> = vec![
        ("db", "pubmed"),
        ("term", "child maltreatment"),
        ("retmode", "json"),
        ("retmax", "1"),
    ];
    if let Some(ref k) = resolved_key {
        query.push(("api_key", k.as_str()));
    }
    if let Some(ref em) = resolved_email {
        query.push(("email", em.as_str()));
    }
    if let Some(t) = resolved_tool {
        query.push(("tool", t));
    }

    println!(
        "{}",
        json!({"event": "progress", "task": "test-pubmed", "step": "request", "percent": 60})
    );

    match get_text_with_retry(
        &client,
        "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esearch.fcgi",
        &query,
        None,
        0,
    ) {
        Ok(body) => match serde_json::from_str::<Value>(&body) {
            Ok(data) => {
                let count = data
                    .get("esearchresult")
                    .and_then(|r| r.get("count"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("0");
                println!(
                    "{}",
                    json!({
                        "event": "done",
                        "task": "test-pubmed",
                        "status": "ok",
                        "result_count": count,
                        "message": format!("PubMed API connection OK (count={}).", count),
                    })
                );
            }
            Err(e) => {
                println!(
                    "{}",
                    json!({"event": "done", "task": "test-pubmed", "status": "error", "error_code": "unknown", "message": format!("Unexpected error: {}", e)})
                );
            }
        },
        Err(HttpError::Status { code, .. }) => {
            println!(
                "{}",
                json!({"event": "done", "task": "test-pubmed", "status": "error", "error_code": code, "message": friendly_http_error("PubMed API", code)})
            );
        }
        Err(HttpError::Network(m)) => {
            println!(
                "{}",
                json!({"event": "done", "task": "test-pubmed", "status": "error", "error_code": "network", "message": format!("Network error reaching PubMed API: {}", m)})
            );
        }
        Err(e) => {
            println!(
                "{}",
                json!({"event": "done", "task": "test-pubmed", "status": "error", "error_code": "unknown", "message": format!("Unexpected error: {}", e.message())})
            );
        }
    }
}

pub fn cmd_test_semantic_scholar(api_key: Option<&str>, api_key_env: Option<&str>) {
    let resolved_key = resolve_secret(api_key, api_key_env, Some("SEMANTIC_SCHOLAR_API_KEY"));
    println!(
        "{}",
        json!({
            "event": "progress",
            "task": "test-semantic-scholar",
            "step": "connect",
            "percent": 30,
            "key_provided": resolved_key.is_some(),
        })
    );

    let client = match build_client(30) {
        Ok(c) => c,
        Err(e) => {
            println!(
                "{}",
                json!({"event": "done", "task": "test-semantic-scholar", "status": "error", "error_code": "client_build", "message": e.message()})
            );
            return;
        }
    };

    let mut headers = HeaderMap::new();
    if let Some(ref k) = resolved_key {
        if let Ok(hv) = HeaderValue::from_str(k) {
            headers.insert("x-api-key", hv);
        }
    }

    let query = [
        ("query", "attention is all you need"),
        ("limit", "1"),
        ("fields", "title"),
    ];

    println!(
        "{}",
        json!({"event": "progress", "task": "test-semantic-scholar", "step": "request", "percent": 60})
    );

    match get_text_with_retry(
        &client,
        "https://api.semanticscholar.org/graph/v1/paper/search",
        &query,
        Some(headers),
        0,
    ) {
        Ok(body) => match serde_json::from_str::<Value>(&body) {
            Ok(data) => {
                let total = data.get("total").and_then(|v| v.as_u64()).unwrap_or(0);
                println!(
                    "{}",
                    json!({
                        "event": "done",
                        "task": "test-semantic-scholar",
                        "status": "ok",
                        "total_results": total,
                        "message": format!("Semantic Scholar API connection OK (total={}).", total),
                    })
                );
            }
            Err(e) => {
                println!(
                    "{}",
                    json!({"event": "done", "task": "test-semantic-scholar", "status": "error", "error_code": "unknown", "message": format!("Unexpected error: {}", e)})
                );
            }
        },
        Err(HttpError::Status { code, .. }) => {
            println!(
                "{}",
                json!({"event": "done", "task": "test-semantic-scholar", "status": "error", "error_code": code, "message": friendly_http_error("Semantic Scholar API", code)})
            );
        }
        Err(HttpError::Network(m)) => {
            println!(
                "{}",
                json!({"event": "done", "task": "test-semantic-scholar", "status": "error", "error_code": "network", "message": format!("Network error reaching Semantic Scholar API: {}", m)})
            );
        }
        Err(e) => {
            println!(
                "{}",
                json!({"event": "done", "task": "test-semantic-scholar", "status": "error", "error_code": "unknown", "message": format!("Unexpected error: {}", e.message())})
            );
        }
    }
}

pub fn cmd_test_db(db_name: &str, query_term: &str) {
    if db_name != "pubmed" {
        emit::fail(
            "UNSUPPORTED_DB",
            &format!(
                "Database '{}' is not supported. Currently supported: pubmed.",
                db_name
            ),
        );
    }

    let Some(api_key) = resolve_secret(None, None, Some("NCBI_API_KEY")) else {
        emit::fail(
            "NCBI_API_KEY_MISSING",
            "NCBI_API_KEY environment variable is not set. Set it to your NCBI API key to use PubMed.",
        );
    };
    let email = resolve_secret(None, None, Some("NCBI_EMAIL"));
    let tool = resolve_secret(None, None, Some("NCBI_TOOL"));

    let mut warnings = Vec::new();
    if email.is_none() {
        warnings.push("NCBI_EMAIL is not set; NCBI recommends including an email for better service.");
    }
    if tool.is_none() {
        warnings.push("NCBI_TOOL is not set; NCBI recommends including a tool name.");
    }

    println!(
        "{}",
        json!({
            "event": "progress",
            "task": "test-db",
            "step": "connect",
            "percent": 30,
            "db": db_name,
            "key_provided": true,
            "email_provided": email.is_some(),
            "tool_provided": tool.is_some(),
        })
    );

    let client = match build_client(30) {
        Ok(c) => c,
        Err(e) => emit::fail("PUBMED_TIMEOUT", e.message()),
    };

    let mut query: Vec<(&str, &str)> = vec![
        ("db", "pubmed"),
        ("term", query_term),
        ("retmode", "json"),
        ("retmax", "1"),
        ("api_key", api_key.as_str()),
    ];
    if let Some(ref em) = email {
        query.push(("email", em.as_str()));
    }
    if let Some(ref t) = tool {
        query.push(("tool", t.as_str()));
    }

    println!(
        "{}",
        json!({"event": "progress", "task": "test-db", "step": "request", "percent": 60, "db": db_name, "query": query_term})
    );

    let body = match get_text_with_retry(
        &client,
        "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esearch.fcgi",
        &query,
        None,
        0,
    ) {
        Ok(b) => b,
        Err(HttpError::Status { code, message }) => {
            println!(
                "{}",
                json!({"event": "progress", "task": "test-db", "step": "request", "percent": 60, "db": db_name, "query": query_term, "http_status": code})
            );
            emit::fail("PUBMED_REQUEST_FAILED", &format!("PubMed API returned {}", message));
        }
        Err(e) => emit::fail("PUBMED_TIMEOUT", &format!("PubMed API request failed: {}", e.message())),
    };

    println!(
        "{}",
        json!({"event": "progress", "task": "test-db", "step": "parse", "percent": 80, "db": db_name})
    );

    let data: Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(e) => emit::fail(
            "PUBMED_INVALID_RESPONSE",
            &format!("Failed to parse PubMed response as JSON: {}", e),
        ),
    };

    let esr = data.get("esearchresult").and_then(|v| v.as_object());
    let result_count: u64 = esr
        .and_then(|o| o.get("count"))
        .and_then(|v| v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_u64()))
        .unwrap_or(0);
    let sample_pmid = esr
        .and_then(|o| o.get("idlist"))
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .and_then(|v| v.as_str());

    if result_count == 0 && sample_pmid.is_none() {
        emit::fail(
            "PUBMED_INVALID_RESPONSE",
            "PubMed response contained no results.",
        );
    }

    let mut ev = json!({
        "event": "done",
        "task": "test-db",
        "db": db_name,
        "ok": true,
        "result_count": result_count,
        "sample_pmid": sample_pmid,
        "key_provided": true,
    });
    if !warnings.is_empty() {
        if let Some(obj) = ev.as_object_mut() {
            obj.insert("warnings".to_string(), json!(warnings));
        }
    }
    println!("{}", ev);
}
