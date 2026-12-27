//! PubMed / NCBI E-utilities verification client (`citations/db_pubmed.py`).

use std::thread;
use std::time::Duration;

use regex::Regex;
use reqwest::blocking::Client;
use serde_json::{json, Value};

use crate::citations_db::{compare_reference, unmatched_comparison};
use crate::http_client::{build_client, get_text_with_retry, resolve_secret};

const ESEARCH_URL: &str = "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esearch.fcgi";
const ESUMMARY_URL: &str = "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esummary.fcgi";
const REQUEST_DELAY_MS: u64 = 500;
const MAX_RETRIES: usize = 2; // 1 initial + 2 retries = 3 total attempts

pub fn extract_pubmed_fields(summary: &Value) -> Value {
    let title = summary.get("title").cloned().unwrap_or(Value::Null);
    let authors: Vec<String> = summary
        .get("authors")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(|v| v.as_str()).map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let journal = summary.get("source").cloned().unwrap_or(Value::Null);
    let year_re = Regex::new(r"(\d{4})").unwrap();
    let year = summary
        .get("pubdate")
        .and_then(|v| v.as_str())
        .and_then(|s| year_re.find(s))
        .and_then(|m| m.as_str().parse::<i64>().ok())
        .map(|y| json!(y))
        .unwrap_or(Value::Null);

    let doi = summary
        .get("articleids")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|id| id.get("idtype").and_then(|v| v.as_str()) == Some("doi"))
                .and_then(|id| id.get("value").cloned())
        })
        .unwrap_or(Value::Null);

    json!({
        "title": title,
        "authors": authors,
        "year": year,
        "journal": journal,
        "volume": summary.get("volume").cloned().unwrap_or(Value::Null),
        "issue": summary.get("issue").cloned().unwrap_or(Value::Null),
        "pages": summary.get("pages").cloned().unwrap_or(Value::Null),
        "pmid": summary.get("uid").cloned().unwrap_or(Value::Null),
        "doi": doi,
    })
}

fn esearch(
    client: &Client,
    term: &str,
    api_key: &str,
    email: Option<&str>,
    tool: Option<&str>,
) -> Option<String> {
    let mut query = vec![
        ("db", "pubmed"),
        ("term", term),
        ("retmode", "json"),
        ("retmax", "1"),
        ("api_key", api_key),
    ];
    if let Some(em) = email {
        query.push(("email", em));
    }
    if let Some(t) = tool {
        query.push(("tool", t));
    }
    let body = get_text_with_retry(client, ESEARCH_URL, &query, None, MAX_RETRIES).ok()?;
    let data: Value = serde_json::from_str(&body).ok()?;
    data.get("esearchresult")?
        .get("idlist")?
        .as_array()?
        .first()?
        .as_str()
        .map(String::from)
}

fn fetch_summary(
    client: &Client,
    pmid: &str,
    api_key: &str,
    email: Option<&str>,
    tool: Option<&str>,
) -> Option<Value> {
    let mut query = vec![
        ("db", "pubmed"),
        ("id", pmid),
        ("retmode", "json"),
        ("api_key", api_key),
    ];
    if let Some(em) = email {
        query.push(("email", em));
    }
    if let Some(t) = tool {
        query.push(("tool", t));
    }
    let body = get_text_with_retry(client, ESUMMARY_URL, &query, None, MAX_RETRIES).ok()?;
    let data: Value = serde_json::from_str(&body).ok()?;
    let result = data.get("result")?;
    let uid = result.get("uids")?.as_array()?.first()?.as_str()?;
    result.get(uid).cloned()
}

fn first_author_surname(authors: &[Value]) -> String {
    let Some(first) = authors.first().and_then(|v| v.as_str()) else {
        return String::new();
    };
    let part = first.split(',').next().unwrap_or(first);
    part.split_whitespace()
        .next()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_string()
}

fn verify_single(
    client: &Client,
    ref_id: &str,
    parsed: &Value,
    ref_obj: &Value,
    api_key: &str,
    email: Option<&str>,
    tool: Option<&str>,
) -> Value {
    let pmid = parsed.get("pmid").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    let doi = parsed.get("doi").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    let title = parsed.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let authors = parsed.get("authors").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let year = parsed.get("year").and_then(|v| v.as_i64());

    // Priority 1: PMID
    if let Some(p) = pmid {
        if let Some(summary) = fetch_summary(client, p, api_key, email, tool) {
            let pm = extract_pubmed_fields(&summary);
            let comparison = compare_reference(ref_obj, &pm, "pmid", "pubmed");
            return json!({
                "reference_id": ref_id,
                "status": "matched",
                "method": "pmid",
                "db_source": "PubMed",
                "original": ref_obj,
                "pubmed_result": pm,
                "comparison": comparison,
                "error": Value::Null,
            });
        }
    }

    // Priority 2: DOI
    if let Some(d) = doi {
        let term = format!("{}[doi]", d);
        if let Some(hit) = esearch(client, &term, api_key, email, tool) {
            if let Some(summary) = fetch_summary(client, &hit, api_key, email, tool) {
                let pm = extract_pubmed_fields(&summary);
                let comparison = compare_reference(ref_obj, &pm, "doi", "pubmed");
                return json!({
                    "reference_id": ref_id,
                    "status": "matched",
                    "method": "doi",
                    "db_source": "PubMed",
                    "original": ref_obj,
                    "pubmed_result": pm,
                    "comparison": comparison,
                    "error": Value::Null,
                });
            }
        }
    }

    // Priority 3: title + first author + year
    if !title.is_empty() {
        let mut terms = vec![format!("\"{}\"[ti]", title)];
        let fa = first_author_surname(&authors);
        if !fa.is_empty() {
            terms.push(format!("{}[au]", fa));
        }
        if let Some(y) = year {
            terms.push(format!("{}[dp]", y));
        }
        let term = terms.join(" AND ");
        if let Some(hit) = esearch(client, &term, api_key, email, tool) {
            if let Some(summary) = fetch_summary(client, &hit, api_key, email, tool) {
                let pm = extract_pubmed_fields(&summary);
                let comparison = compare_reference(ref_obj, &pm, "title_author_year", "pubmed");
                return json!({
                    "reference_id": ref_id,
                    "status": "matched",
                    "method": "title_author_year",
                    "db_source": "PubMed",
                    "original": ref_obj,
                    "pubmed_result": pm,
                    "comparison": comparison,
                    "error": Value::Null,
                });
            }
        }

        // Priority 4: title only
        let title_term = format!("\"{}\"[ti]", title);
        if let Some(hit) = esearch(client, &title_term, api_key, email, tool) {
            if let Some(summary) = fetch_summary(client, &hit, api_key, email, tool) {
                let pm = extract_pubmed_fields(&summary);
                let comparison = compare_reference(ref_obj, &pm, "title", "pubmed");
                return json!({
                    "reference_id": ref_id,
                    "status": "matched",
                    "method": "title",
                    "db_source": "PubMed",
                    "original": ref_obj,
                    "pubmed_result": pm,
                    "comparison": comparison,
                    "error": Value::Null,
                });
            }
        }
    }

    let method = if pmid.is_some() {
        "pmid"
    } else if doi.is_some() {
        "doi"
    } else if !title.is_empty() {
        "title_author_year"
    } else {
        "none"
    };
    json!({
        "reference_id": ref_id,
        "status": "unmatched",
        "method": method,
        "db_source": "PubMed",
        "original": ref_obj,
        "pubmed_result": Value::Null,
        "comparison": unmatched_comparison(method, "No match found on PubMed"),
        "error": Value::Null,
    })
}

pub fn verify_pubmed(references_split: &Value) -> Result<Value, String> {
    let Some(api_key) = resolve_secret(None, None, Some("NCBI_API_KEY")) else {
        return Err("NCBI_API_KEY environment variable is not set.".to_string());
    };
    let email = resolve_secret(None, None, Some("NCBI_EMAIL"));
    let tool = resolve_secret(None, None, Some("NCBI_TOOL"));

    let client = build_client(30).map_err(|e| e.message().to_string())?;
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
        let res = verify_single(
            &client,
            ref_id,
            parsed,
            ref_obj,
            &api_key,
            email.as_deref(),
            tool.as_deref(),
        );
        if res.get("status").and_then(|v| v.as_str()) == Some("matched") {
            matched += 1;
        } else {
            unmatched += 1;
        }
        results.push(res);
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
    fn test_extract_pubmed_fields() {
        let summary = json!({
            "uid": "12345678",
            "title": "Sample PubMed Title.",
            "authors": [{"name": "Smith J"}, {"name": "Doe A"}],
            "source": "J Test Med",
            "pubdate": "2022 Mar",
            "volume": "12",
            "issue": "3",
            "pages": "45-50",
            "articleids": [{"idtype": "doi", "value": "10.1000/pm"}]
        });
        let f = extract_pubmed_fields(&summary);
        assert_eq!(f["pmid"], "12345678");
        assert_eq!(f["year"], 2022);
        assert_eq!(f["doi"], "10.1000/pm");
        assert_eq!(f["authors"][0], "Smith J");
    }
}
