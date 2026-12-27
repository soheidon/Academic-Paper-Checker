//! Semantic Scholar Academic Graph API client (`citations/db_semantic_scholar.py`).

use std::thread;
use std::time::Duration;

use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::{json, Value};

use crate::citations_db::{compare_reference, error_result, unmatched_comparison};
use crate::http_client::{build_client, get_text_with_retry, HttpError};

const SS_SEARCH_URL: &str = "https://api.semanticscholar.org/graph/v1/paper/search";
const FIELDS: &str = "title,authors,year,journal,externalIds,publicationTypes";
const REQUEST_DELAY_MS: u64 = 1000;
const MAX_RETRIES: usize = 2; // 1 initial + 2 retries = 3 total attempts

pub fn extract_ss_fields(paper: &Value) -> Value {
    let authors: Vec<String> = paper
        .get("authors")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(String::from))
                .collect()
        })
        .unwrap_or_default();

    let journal = paper
        .get("journal")
        .and_then(|j| j.as_object())
        .and_then(|o| o.get("name").cloned())
        .unwrap_or(Value::Null);

    let doi = paper
        .get("externalIds")
        .and_then(|e| e.get("DOI"))
        .cloned()
        .unwrap_or(Value::Null);

    json!({
        "title": paper.get("title").cloned().unwrap_or(Value::Null),
        "authors": authors,
        "year": paper.get("year").cloned().unwrap_or(Value::Null),
        "journal": journal,
        "doi": doi,
        "paperId": paper.get("paperId").cloned().unwrap_or(Value::Null),
        "publicationTypes": paper.get("publicationTypes").cloned().unwrap_or_else(|| json!([])),
    })
}

fn search_ss(client: &Client, ref_id: &str, ref_obj: &Value, q: &str, headers: &HeaderMap, method: &str) -> Value {
    let query = [("query", q), ("limit", "5"), ("fields", FIELDS)];
    match get_text_with_retry(client, SS_SEARCH_URL, &query, Some(headers.clone()), MAX_RETRIES) {
        Ok(body) => {
            if body.trim().is_empty() {
                return json!({
                    "reference_id": ref_id,
                    "status": "unmatched",
                    "method": method,
                    "db_source": "Semantic Scholar",
                    "original": ref_obj,
                    "ss_result": Value::Null,
                    "comparison": unmatched_comparison(method, "Empty response from Semantic Scholar"),
                    "error": Value::Null,
                });
            }
            let Ok(data) = serde_json::from_str::<Value>(&body) else {
                return error_result(
                    ref_id,
                    ref_obj,
                    "Semantic Scholar",
                    method,
                    "Could not parse Semantic Scholar response as JSON",
                );
            };
            let Some(best) = data
                .get("data")
                .and_then(|v| v.as_array())
                .and_then(|arr| arr.first())
            else {
                return json!({
                    "reference_id": ref_id,
                    "status": "unmatched",
                    "method": method,
                    "db_source": "Semantic Scholar",
                    "original": ref_obj,
                    "ss_result": Value::Null,
                    "comparison": unmatched_comparison(method, "No results found on Semantic Scholar"),
                    "error": Value::Null,
                });
            };
            let ss = extract_ss_fields(best);
            let comparison = compare_reference(ref_obj, &ss, method, "ss");
            json!({
                "reference_id": ref_id,
                "status": "matched",
                "method": method,
                "db_source": "Semantic Scholar",
                "original": ref_obj,
                "ss_result": ss,
                "comparison": comparison,
                "error": Value::Null,
            })
        }
        Err(HttpError::Status { code, .. }) => error_result(
            ref_id,
            ref_obj,
            "Semantic Scholar",
            method,
            &format!("HTTP {} from Semantic Scholar", code),
        ),
        Err(e) => error_result(ref_id, ref_obj, "Semantic Scholar", method, e.message()),
    }
}

fn first_surname(authors: &[Value]) -> Option<String> {
    let first = authors.first()?.as_str()?;
    let part = first.split(',').next().unwrap_or(first);
    let s = part.split_whitespace().next()?.trim_end_matches('.');
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

pub fn verify_semantic_scholar(references_split: &Value, api_key: Option<&str>) -> Result<Value, String> {
    let client = build_client(30).map_err(|e| e.message().to_string())?;
    let mut headers = HeaderMap::new();
    if let Some(k) = api_key.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(hv) = HeaderValue::from_str(k) {
            headers.insert("x-api-key", hv);
        }
    }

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
        let ref_id = ref_obj.get("reference_id").and_then(|v| v.as_str()).unwrap_or("?");
        let parsed = ref_obj.get("parsed").unwrap_or(&Value::Null);
        let has_doi = parsed.get("doi").and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty());
        let has_pmid = parsed.get("pmid").and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty());

        if has_doi || has_pmid {
            results.push(json!({
                "reference_id": ref_id,
                "status": "unmatched",
                "method": "skipped",
                "db_source": "Semantic Scholar",
                "original": ref_obj,
                "ss_result": Value::Null,
                "comparison": {
                    "exists": false,
                    "matched_by": Value::Null,
                    "title_match": "unknown",
                    "authors_match": "unknown",
                    "year_match": "unknown",
                    "journal_match": "unknown",
                    "metadata_errors": [],
                },
                "error": Value::Null,
            }));
            unmatched += 1;
            continue;
        }

        let title = parsed.get("title").and_then(|v| v.as_str()).unwrap_or("").trim();
        let authors = parsed.get("authors").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let year = parsed.get("year").and_then(|v| v.as_i64());
        let first_author = first_surname(&authors);

        let mut res: Option<Value> = None;
        if !title.is_empty() {
            if let (Some(fa), Some(y)) = (&first_author, year) {
                let r = search_ss(&client, ref_id, ref_obj, &format!("{} {} {}", title, fa, y), &headers, "title_author_year");
                if r.get("status").and_then(|v| v.as_str()) == Some("matched") {
                    res = Some(r);
                }
            }
            if res.is_none() {
                if let Some(y) = year {
                    let r = search_ss(&client, ref_id, ref_obj, &format!("{} {}", title, y), &headers, "title_year");
                    if r.get("status").and_then(|v| v.as_str()) == Some("matched") {
                        res = Some(r);
                    }
                }
            }
            if res.is_none() {
                res = Some(search_ss(&client, ref_id, ref_obj, title, &headers, "title"));
            }
        }

        let final_res = res.unwrap_or_else(|| {
            json!({
                "reference_id": ref_id,
                "status": "unmatched",
                "method": "title",
                "db_source": "Semantic Scholar",
                "original": ref_obj,
                "ss_result": Value::Null,
                "comparison": unmatched_comparison("title", "No search terms available (missing title)"),
                "error": Value::Null,
            })
        });

        if final_res.get("status").and_then(|v| v.as_str()) == Some("matched") {
            matched += 1;
        } else {
            unmatched += 1;
        }
        results.push(final_res);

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
    fn test_extract_ss_fields() {
        let paper = json!({
            "paperId": "abc123",
            "title": "Attention Is All You Need",
            "authors": [{"name": "Vaswani A."}],
            "year": 2017,
            "journal": {"name": "NeurIPS"},
            "externalIds": {"DOI": "10.5555/test"},
            "publicationTypes": ["Conference"]
        });
        let f = extract_ss_fields(&paper);
        assert_eq!(f["paperId"], "abc123");
        assert_eq!(f["year"], 2017);
        assert_eq!(f["journal"], "NeurIPS");
        assert_eq!(f["doi"], "10.5555/test");
    }
}
