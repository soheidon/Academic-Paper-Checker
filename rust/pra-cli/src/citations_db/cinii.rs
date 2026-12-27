//! CiNii Research OpenSearch API client (`citations/db_cinii.py`).

use std::thread;
use std::time::Duration;

use regex::Regex;
use reqwest::blocking::Client;
use serde_json::{json, Value};

use crate::citations_db::{compare_reference, error_result, unmatched_comparison};
use crate::http_client::{build_client, get_text_with_retry, HttpError};

const CINII_OPENSEARCH_URL: &str = "https://cir.nii.ac.jp/opensearch/v2/articles";
const CINII_CRID_URL: &str = "https://cir.nii.ac.jp/crid";
const REQUEST_DELAY_MS: u64 = 1000;
const MAX_RETRIES: usize = 2; // 1 initial + 2 retries = 3 total attempts

fn pick_first_str(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Some(Value::Array(arr)) => arr.iter().find_map(|x| {
            if let Some(s) = x.as_str().filter(|s| !s.trim().is_empty()) {
                Some(s.trim().to_string())
            } else {
                x.get("@value")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.trim().to_string())
            }
        }),
        _ => None,
    }
}

fn extract_graph_items(data: &Value) -> Vec<Value> {
    let Some(graph) = data.get("@graph").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in graph {
        if !item.is_object() {
            continue;
        }
        let types: Vec<&str> = match item.get("@type") {
            Some(Value::String(s)) => vec![s.as_str()],
            Some(Value::Array(arr)) => arr.iter().filter_map(|x| x.as_str()).collect(),
            _ => Vec::new(),
        };
        let is_resource = types.iter().any(|t| {
            *t == "dc: bibliographicResource"
                || *t == "foaf: Document"
                || t.contains("bibliographicResource")
        });
        if is_resource {
            out.push(item.clone());
        }
    }
    out
}

pub fn extract_cinii_fields(item: &Value) -> Value {
    let crid = item
        .get("@id")
        .and_then(|v| v.as_str())
        .and_then(|id| id.rsplit("crid/").next().filter(|_| id.contains("crid/")))
        .map(|s| s.trim_end_matches(".json").trim_matches('#').to_string());

    let title = pick_first_str(item.get("dc:title"));
    let authors: Vec<String> = match item.get("dc:creator") {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|a| a.as_str().filter(|s| !s.trim().is_empty()).map(String::from))
            .collect(),
        Some(Value::String(s)) if !s.trim().is_empty() => vec![s.trim().to_string()],
        _ => Vec::new(),
    };

    let date_str = pick_first_str(item.get("prism:publicationDate"))
        .or_else(|| pick_first_str(item.get("dc:date")))
        .or_else(|| pick_first_str(item.get("foaf:date")))
        .unwrap_or_default();
    let year_re = Regex::new(r"(\d{4})").unwrap();
    let year = year_re
        .find(&date_str)
        .and_then(|m| m.as_str().parse::<i64>().ok());

    let journal = pick_first_str(item.get("prism:publicationName"))
        .or_else(|| pick_first_str(item.get("dc:source")));
    let volume = item.get("prism:volume").cloned().unwrap_or(Value::Null);
    let issue = item.get("prism:number").cloned().unwrap_or(Value::Null);
    let start_page = item.get("prism:startingPage").and_then(|v| {
        v.as_str()
            .map(String::from)
            .or_else(|| v.as_i64().map(|n| n.to_string()))
    });
    let end_page = item.get("prism:endingPage").and_then(|v| {
        v.as_str()
            .map(String::from)
            .or_else(|| v.as_i64().map(|n| n.to_string()))
    });
    let pages = match (start_page, end_page) {
        (Some(s), Some(e)) => json!(format!("{}-{}", s, e)),
        (Some(s), None) => json!(s),
        _ => Value::Null,
    };

    let mut doi = pick_first_str(item.get("dc:identifier"));
    if let Some(ref d) = doi {
        if !d.starts_with("10.") {
            doi = None;
        }
    }
    if doi.is_none() {
        let subjects: Vec<&str> = match item.get("dc:subject") {
            Some(Value::Array(arr)) => arr.iter().filter_map(|x| x.as_str()).collect(),
            Some(Value::String(s)) => vec![s.as_str()],
            _ => Vec::new(),
        };
        for subj in subjects {
            if let Some(rest) = subj.split("doi.org/").nth(1) {
                let cleaned = rest.trim();
                if !cleaned.is_empty() {
                    doi = Some(cleaned.to_string());
                    break;
                }
            }
        }
    }
    let pub_type = pick_first_str(item.get("dc:type")).unwrap_or_else(|| "article".to_string());

    json!({
        "crid": crid,
        "title": title,
        "authors": authors,
        "year": year,
        "journal": journal,
        "volume": volume,
        "issue": issue,
        "pages": pages,
        "doi": doi,
        "type": pub_type,
    })
}

fn fetch_crid_detail(client: &Client, crid: &str, appid: &str) -> Option<Value> {
    let url = format!("{}/{}.json", CINII_CRID_URL, crid);
    let body = get_text_with_retry(client, &url, &[("appid", appid)], None, MAX_RETRIES).ok()?;
    let data: Value = serde_json::from_str(&body).ok()?;
    if data.get("@graph").is_some() {
        let items = extract_graph_items(&data);
        items.first().map(extract_cinii_fields)
    } else if data.is_object() {
        Some(extract_cinii_fields(&data))
    } else {
        None
    }
}

pub fn merge_detail(base: &Value, detail: &Value) -> Value {
    let mut merged = base.clone();
    let Some(mo) = merged.as_object_mut() else {
        return merged;
    };
    for field in ["journal", "volume", "issue", "pages", "doi"] {
        let base_empty = mo
            .get(field)
            .is_none_or(|v| v.is_null() || v.as_str().is_some_and(|s| s.is_empty()));
        if base_empty {
            if let Some(dv) = detail.get(field).filter(|v| !v.is_null() && !v.as_str().is_some_and(|s| s.is_empty())) {
                mo.insert(field.to_string(), dv.clone());
            }
        }
    }
    let base_authors_len = mo.get("authors").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
    let det_authors_len = detail.get("authors").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
    if det_authors_len > base_authors_len {
        if let Some(a) = detail.get("authors") {
            mo.insert("authors".to_string(), a.clone());
        }
    }
    let base_title_len = mo.get("title").and_then(|v| v.as_str()).map(|s| s.len()).unwrap_or(0);
    let det_title_len = detail.get("title").and_then(|v| v.as_str()).map(|s| s.len()).unwrap_or(0);
    if det_title_len > base_title_len {
        if let Some(t) = detail.get("title") {
            mo.insert("title".to_string(), t.clone());
        }
    }
    merged
}

fn search_cinii(client: &Client, ref_id: &str, ref_obj: &Value, q: &str, appid: &str, method: &str) -> Value {
    let query = [
        ("appid", appid),
        ("format", "json"),
        ("q", q),
        ("count", "5"),
    ];
    match get_text_with_retry(client, CINII_OPENSEARCH_URL, &query, None, MAX_RETRIES) {
        Ok(body) => {
            if body.trim().is_empty() {
                return json!({
                    "reference_id": ref_id,
                    "status": "unmatched",
                    "method": method,
                    "db_source": "CiNii",
                    "original": ref_obj,
                    "cinii_result": Value::Null,
                    "comparison": unmatched_comparison(method, "Empty response from CiNii Research"),
                    "error": Value::Null,
                });
            }
            let Ok(data) = serde_json::from_str::<Value>(&body) else {
                return error_result(
                    ref_id,
                    ref_obj,
                    "CiNii",
                    method,
                    "Could not parse CiNii Research response as JSON",
                );
            };
            let items = extract_graph_items(&data);
            let Some(best) = items.first() else {
                return json!({
                    "reference_id": ref_id,
                    "status": "unmatched",
                    "method": method,
                    "db_source": "CiNii",
                    "original": ref_obj,
                    "cinii_result": Value::Null,
                    "comparison": unmatched_comparison(method, "No results found on CiNii Research"),
                    "error": Value::Null,
                });
            };
            let mut cinii_res = extract_cinii_fields(best);
            if let Some(crid) = cinii_res.get("crid").and_then(|v| v.as_str()).map(String::from) {
                if let Some(detail) = fetch_crid_detail(client, &crid, appid) {
                    cinii_res = merge_detail(&cinii_res, &detail);
                }
            }
            let comparison = compare_reference(ref_obj, &cinii_res, method, "cinii");
            json!({
                "reference_id": ref_id,
                "status": "matched",
                "method": method,
                "db_source": "CiNii",
                "original": ref_obj,
                "cinii_result": cinii_res,
                "comparison": comparison,
                "error": Value::Null,
            })
        }
        Err(HttpError::Status { code, .. }) => error_result(
            ref_id,
            ref_obj,
            "CiNii",
            method,
            &format!("HTTP {} from CiNii Research", code),
        ),
        Err(e) => error_result(ref_id, ref_obj, "CiNii", method, e.message()),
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

pub fn verify_cinii(references_split: &Value, appid: &str) -> Result<Value, String> {
    if appid.trim().is_empty() {
        return Ok(json!({
            "total_verified": 0,
            "matched_count": 0,
            "unmatched_count": 0,
            "items": [],
        }));
    }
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
        let ref_id = ref_obj.get("reference_id").and_then(|v| v.as_str()).unwrap_or("?");
        let parsed = ref_obj.get("parsed").unwrap_or(&Value::Null);
        let has_doi = parsed.get("doi").and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty());
        let has_pmid = parsed.get("pmid").and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty());

        if has_doi || has_pmid {
            results.push(json!({
                "reference_id": ref_id,
                "status": "unmatched",
                "method": "skipped",
                "db_source": "CiNii",
                "original": ref_obj,
                "cinii_result": Value::Null,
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
                let r = search_cinii(&client, ref_id, ref_obj, &format!("{} {} {}", title, fa, y), appid, "title_author_year");
                if r.get("status").and_then(|v| v.as_str()) == Some("matched") {
                    res = Some(r);
                }
            }
            if res.is_none() {
                res = Some(search_cinii(&client, ref_id, ref_obj, title, appid, "title"));
            }
        }

        let final_res = res.unwrap_or_else(|| {
            json!({
                "reference_id": ref_id,
                "status": "unmatched",
                "method": "title",
                "db_source": "CiNii",
                "original": ref_obj,
                "cinii_result": Value::Null,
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
    fn test_extract_cinii_graph_and_fields() {
        let data = json!({
            "@graph": [
                {
                    "@id": "https://cir.nii.ac.jp/crid/1234567890",
                    "@type": "dc: bibliographicResource",
                    "dc:title": ["日本語テスト論文"],
                    "dc:creator": ["山田 太郎"],
                    "prism:publicationName": "日本テスト学会誌",
                    "prism:publicationDate": "2023-04",
                    "prism:volume": "15",
                    "prism:number": "2",
                    "prism:startingPage": "10",
                    "prism:endingPage": "20",
                    "dc:subject": ["https://doi.org/10.1234/cinii.test"],
                    "dc:type": "journal article"
                }
            ]
        });
        let items = extract_graph_items(&data);
        assert_eq!(items.len(), 1);
        let f = extract_cinii_fields(&items[0]);
        assert_eq!(f["crid"], "1234567890");
        assert_eq!(f["title"], "日本語テスト論文");
        assert_eq!(f["year"], 2023);
        assert_eq!(f["pages"], "10-20");
        assert_eq!(f["doi"], "10.1234/cinii.test");
        assert_eq!(f["type"], "journal article");

        let detail = json!({
            "journal": "詳細誌名",
            "pages": "10-25",
            "doi": "10.9999/detail"
        });
        let base_missing = json!({"journal": null, "pages": null, "doi": null, "authors": [], "title": "短"});
        let merged = merge_detail(&base_missing, &detail);
        assert_eq!(merged["journal"], "詳細誌名");
        assert_eq!(merged["pages"], "10-25");
        assert_eq!(merged["doi"], "10.9999/detail");
    }
}
