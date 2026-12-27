//! Crossref REST API client (`citations/db_verify.py`).

use std::thread;
use std::time::Duration;

use reqwest::blocking::Client;
use serde_json::{json, Value};

use crate::citations_db::{compare_reference, error_result, unmatched_comparison};
use crate::http_client::{build_client, get_text_with_retry, HttpError};

const CROSSREF_WORKS_URL: &str = "https://api.crossref.org/works/";
const CROSSREF_SEARCH_URL: &str = "https://api.crossref.org/works";
const REQUEST_DELAY_MS: u64 = 1000;
const MAX_RETRIES: usize = 2; // 1 initial + 2 retries = 3 total attempts

pub fn extract_crossref_fields(message: &Value) -> Value {
    let title = message
        .get("title")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or(Value::Null);

    let authors: Vec<String> = message
        .get("author")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    let family = a.get("family").and_then(|v| v.as_str()).unwrap_or("");
                    if family.is_empty() {
                        return None;
                    }
                    let given = a.get("given").and_then(|v| v.as_str()).unwrap_or("");
                    if given.is_empty() {
                        Some(family.to_string())
                    } else {
                        Some(format!("{} {}", family, given))
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let published = message
        .get("published-print")
        .or_else(|| message.get("published-online"));
    let year = published
        .and_then(|p| p.get("date-parts"))
        .and_then(|dp| dp.as_array())
        .and_then(|a| a.first())
        .and_then(|row| row.as_array())
        .and_then(|r| r.first())
        .cloned()
        .unwrap_or(Value::Null);

    let journal = message
        .get("container-title")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or(Value::Null);

    json!({
        "title": title,
        "authors": authors,
        "year": year,
        "journal": journal,
        "volume": message.get("volume").cloned().unwrap_or(Value::Null),
        "issue": message.get("issue").cloned().unwrap_or(Value::Null),
        "pages": message.get("page").cloned().unwrap_or(Value::Null),
        "doi": message.get("DOI").cloned().unwrap_or(Value::Null),
        "type": message.get("type").cloned().unwrap_or(Value::Null),
    })
}

fn verify_by_doi(client: &Client, ref_id: &str, doi: &str, ref_obj: &Value) -> Value {
    let encoded: String = doi
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{:02X}", b),
        })
        .collect();
    let url = format!("{}{}", CROSSREF_WORKS_URL, encoded);

    match get_text_with_retry(client, &url, &[], None, MAX_RETRIES) {
        Ok(body) => match serde_json::from_str::<Value>(&body) {
            Ok(data) => {
                let message = data.get("message").unwrap_or(&Value::Null);
                let cr = extract_crossref_fields(message);
                let comparison = compare_reference(ref_obj, &cr, "doi", "crossref");
                json!({
                    "reference_id": ref_id,
                    "status": "matched",
                    "method": "doi",
                    "db_source": "Crossref",
                    "original": ref_obj,
                    "crossref_result": cr,
                    "comparison": comparison,
                    "error": Value::Null,
                })
            }
            Err(e) => error_result(ref_id, ref_obj, "Crossref", "doi", &format!("Parse error: {}", e)),
        },
        Err(HttpError::Status { code: 404, .. }) => json!({
            "reference_id": ref_id,
            "status": "unmatched",
            "method": "doi",
            "db_source": "Crossref",
            "original": ref_obj,
            "crossref_result": Value::Null,
            "comparison": unmatched_comparison("doi", "DOI not found on Crossref"),
            "error": Value::Null,
        }),
        Err(e) => error_result(ref_id, ref_obj, "Crossref", "doi", e.message()),
    }
}

fn verify_by_search(client: &Client, ref_id: &str, parsed: &Value, ref_obj: &Value) -> Value {
    let title = parsed.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let journal = parsed.get("journal").and_then(|v| v.as_str()).unwrap_or("");
    let primary = if !title.is_empty() { title } else { journal };
    if primary.is_empty() {
        return error_result(
            ref_id,
            ref_obj,
            "Crossref",
            "title_search",
            "No title or journal to search with",
        );
    }

    let mut q_str = primary.to_string();
    if let Some(authors) = parsed.get("authors").and_then(|v| v.as_array()) {
        if let Some(first_author) = authors.first().and_then(|v| v.as_str()) {
            let surname = first_author
                .split_whitespace()
                .last()
                .unwrap_or("")
                .trim_end_matches('.');
            if surname.chars().count() >= 2 {
                q_str.push(' ');
                q_str.push_str(surname);
            }
        }
    }

    let mut query: Vec<(&str, String)> = vec![
        ("query", q_str),
        ("rows", "3".to_string()),
    ];
    if let Some(year) = parsed.get("year").and_then(|v| v.as_i64()) {
        query.push(("filter", format!("year:{}", year)));
    }
    let query_refs: Vec<(&str, &str)> = query.iter().map(|(k, v)| (*k, v.as_str())).collect();

    match get_text_with_retry(client, CROSSREF_SEARCH_URL, &query_refs, None, MAX_RETRIES) {
        Ok(body) => match serde_json::from_str::<Value>(&body) {
            Ok(data) => {
                let items = data
                    .get("message")
                    .and_then(|m| m.get("items"))
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let Some(best) = items.first() else {
                    return json!({
                        "reference_id": ref_id,
                        "status": "unmatched",
                        "method": "title_search",
                        "db_source": "Crossref",
                        "original": ref_obj,
                        "crossref_result": Value::Null,
                        "comparison": unmatched_comparison("title_search", "No results found on Crossref"),
                        "error": Value::Null,
                    });
                };
                let cr = extract_crossref_fields(best);
                let comparison = compare_reference(ref_obj, &cr, "title_search", "crossref");
                json!({
                    "reference_id": ref_id,
                    "status": "matched",
                    "method": "title_search",
                    "db_source": "Crossref",
                    "original": ref_obj,
                    "crossref_result": cr,
                    "comparison": comparison,
                    "error": Value::Null,
                })
            }
            Err(e) => error_result(
                ref_id,
                ref_obj,
                "Crossref",
                "title_search",
                &format!("Parse error: {}", e),
            ),
        },
        Err(HttpError::Status { code, .. }) => json!({
            "reference_id": ref_id,
            "status": "unmatched",
            "method": "title_search",
            "db_source": "Crossref",
            "original": ref_obj,
            "crossref_result": Value::Null,
            "comparison": unmatched_comparison("title_search", &format!("Crossref search returned HTTP {}", code)),
            "error": Value::Null,
        }),
        Err(e) => error_result(ref_id, ref_obj, "Crossref", "title_search", e.message()),
    }
}

pub fn verify_crossref(references_split: &Value) -> Result<Value, String> {
    let client = build_client(15).map_err(|e| e.message().to_string())?;
    let items = references_split
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let total = items.len();
    let mut results = Vec::with_capacity(total);
    let mut matched = 0usize;
    let mut unmatched = 0usize;

    for (i, ref_obj) in items.iter().enumerate() {
        let ref_id = ref_obj
            .get("reference_id")
            .and_then(|v| v.as_str())
            .unwrap_or("?");
        let parsed = ref_obj.get("parsed").unwrap_or(&Value::Null);
        let doi = parsed
            .get("doi")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty());

        let result = if let Some(d) = doi {
            verify_by_doi(&client, ref_id, d, ref_obj)
        } else {
            verify_by_search(&client, ref_id, parsed, ref_obj)
        };

        if result.get("status").and_then(|v| v.as_str()) == Some("matched") {
            matched += 1;
        } else {
            unmatched += 1;
        }
        results.push(result);

        if i + 1 < total {
            thread::sleep(Duration::from_millis(REQUEST_DELAY_MS));
        }
    }

    Ok(json!({
        "total_verified": results.len(),
        "matched_count": matched,
        "unmatched_count": unmatched,
        "items": results,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_crossref_fields() {
        let msg = json!({
            "title": ["Test Paper"],
            "author": [{"family": "Smith", "given": "John"}],
            "published-print": {"date-parts": [[2023, 5]]},
            "container-title": ["Nature"],
            "volume": "10",
            "issue": "2",
            "page": "100-110",
            "DOI": "10.1000/xyz",
            "type": "journal-article"
        });
        let fields = extract_crossref_fields(&msg);
        assert_eq!(fields["title"], "Test Paper");
        assert_eq!(fields["authors"][0], "Smith John");
        assert_eq!(fields["year"], 2023);
        assert_eq!(fields["journal"], "Nature");
        assert_eq!(fields["doi"], "10.1000/xyz");
    }
}
