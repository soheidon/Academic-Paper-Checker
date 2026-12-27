//! Manual per-reference candidate search (`citations/manual_search.py`).
//!
//! Supports 5 sources: `crossref`, `pubmed`, `google_books`, `semantic_scholar`, `cinii`.
//! Produces `ManualSearchCandidate` JSON objects compatible with `ManualSearchSection.tsx`
//! and `accept-reference-candidate`.

use std::fs;
use std::path::Path;

use regex::Regex;
use reqwest::blocking::Client;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::citations_db::google_books::{
    build_queries as gb_build_queries, extract_isbn as gb_extract_isbn,
    extract_volume_candidate as gb_extract_volume, score_candidate as gb_score_candidate,
};
use crate::http_client::{build_client, get_text_with_retry, resolve_secret};

const CROSSREF_WORKS_URL: &str = "https://api.crossref.org/works/";
const CROSSREF_SEARCH_URL: &str = "https://api.crossref.org/works";
const ESEARCH_URL: &str = "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esearch.fcgi";
const ESUMMARY_URL: &str = "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esummary.fcgi";
const GOOGLE_BOOKS_URL: &str = "https://www.googleapis.com/books/v1/volumes";
const SS_SEARCH_URL: &str = "https://api.semanticscholar.org/graph/v1/paper/search";
const SS_FIELDS: &str =
    "title,authors,year,journal,externalIds,url,publicationTypes,publicationDate,abstract";
const CINII_OPENSEARCH_URL: &str = "https://cir.nii.ac.jp/opensearch/v2/articles";

const MAX_RETRIES: usize = 2;

/// Short deterministic hash of `source:fields` for filename deduplication.
/// Uses SHA-256 prefix (8 hex chars) to avoid adding an `md5` dependency.
pub fn fields_hash(source: &str, fields_str: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("{}:{}", source, fields_str).as_bytes());
    let digest = hasher.finalize();
    format!("{:02x}{:02x}{:02x}{:02x}", digest[0], digest[1], digest[2], digest[3])
}

fn load_ref(project_dir: &Path, reference_id: &str) -> Result<Option<Value>, String> {
    let refs_path = project_dir.join("citations").join("references_split.json");
    let raw = fs::read_to_string(&refs_path)
        .map_err(|e| format!("Failed to read references_split.json: {}", e))?;
    let data: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Failed to parse references_split.json: {}", e))?;
    let found = data
        .get("items")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|r| r.get("reference_id").and_then(|v| v.as_str()) == Some(reference_id))
                .cloned()
        });
    Ok(found)
}

fn load_llm_item(project_dir: &Path, reference_id: &str) -> Option<Value> {
    let llm_path = project_dir.join("citations").join("references_repaired_llm.json");
    if !llm_path.is_file() {
        return None;
    }
    let raw = fs::read_to_string(&llm_path).ok()?;
    let data: Value = serde_json::from_str(&raw).ok()?;
    data.get("items")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|it| it.get("reference_id").and_then(|v| v.as_str()) == Some(reference_id))
                .cloned()
        })
}

fn first_author_surname(authors: &[String]) -> Option<String> {
    let first = authors.first()?.trim();
    if first.is_empty() {
        return None;
    }
    let cap_re = Regex::new(r"^[A-Z][a-z]{2,}").unwrap();
    let cleaned = first.replace(',', " ");
    let parts: Vec<&str> = cleaned.split_whitespace().collect();
    for part in &parts {
        if cap_re.is_match(part) {
            return Some((*part).to_string());
        }
    }
    parts.last().map(|s| (*s).to_string()).or_else(|| Some(first.to_string()))
}

pub fn get_field_value(ref_obj: &Value, llm_item: Option<&Value>, field_key: &str) -> Option<String> {
    let lp = llm_item.and_then(|li| li.get("parsed"));
    let rp = ref_obj.get("parsed").unwrap_or(&Value::Null);

    let pick_str = |key: &str| -> Option<String> {
        lp.and_then(|p| p.get(key))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                rp.get(key)
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
            })
            .map(String::from)
    };

    match field_key {
        "author" => {
            let authors: Vec<String> = lp
                .and_then(|p| p.get("authors"))
                .and_then(|v| v.as_array())
                .filter(|a| !a.is_empty())
                .or_else(|| rp.get("authors").and_then(|v| v.as_array()))
                .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                .unwrap_or_default();
            first_author_surname(&authors)
        }
        "year" => {
            let val = lp
                .and_then(|p| p.get("year"))
                .filter(|v| !v.is_null())
                .or_else(|| rp.get("year").filter(|v| !v.is_null()))?;
            match val {
                Value::Number(n) => Some(n.to_string()),
                Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
                _ => None,
            }
        }
        "title" => pick_str("title"),
        "journal" => pick_str("journal"),
        "book_title" => lp
            .and_then(|p| p.get("book_title"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(String::from),
        "publisher" => lp
            .and_then(|p| p.get("publisher"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(String::from),
        "doi" => pick_str("doi"),
        "url" => lp
            .and_then(|p| p.get("url"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(String::from),
        "isbn" => lp
            .and_then(|p| p.get("isbn"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(String::from),
        _ => None,
    }
}

fn pick_first_str(val: Option<&Value>) -> Option<String> {
    let v = val?;
    match v {
        Value::Array(arr) => arr.first().and_then(|x| x.as_str()).map(String::from),
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn parse_year(date_str: &str) -> Option<i64> {
    let re = Regex::new(r"(\d{4})").unwrap();
    let m = re.find(date_str)?;
    let y = m.as_str().parse::<i64>().ok()?;
    if (1800..=2100).contains(&y) {
        Some(y)
    } else {
        None
    }
}

fn get_json(
    client: &Client,
    url: &str,
    query: &[(&str, &str)],
    headers: Option<reqwest::header::HeaderMap>,
) -> Option<Value> {
    let body = get_text_with_retry(client, url, query, headers, MAX_RETRIES).ok()?;
    serde_json::from_str(&body).ok()
}

fn urlencode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

// ── Crossref ────────────────────────────────────────────────────────────

pub fn crossref_message_to_candidate(msg: &Value) -> Value {
    let title = pick_first_str(msg.get("title"));
    let authors: Vec<String> = msg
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

    let year = msg
        .get("published-print")
        .or_else(|| msg.get("published-online"))
        .and_then(|p| p.get("date-parts"))
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|v| v.as_i64());

    let journal = pick_first_str(msg.get("container-title"));
    let doi = msg.get("DOI").and_then(|v| v.as_str());
    let cand_id = match doi {
        Some(d) => format!("crossref:{}", d),
        None => format!("crossref:{}", title.as_deref().unwrap_or("")),
    };

    json!({
        "candidate_id": cand_id,
        "source": "crossref",
        "title": title,
        "authors": authors,
        "year": year,
        "journal": journal,
        "publisher": msg.get("publisher").cloned().unwrap_or(Value::Null),
        "volume": msg.get("volume").cloned().unwrap_or(Value::Null),
        "issue": msg.get("issue").cloned().unwrap_or(Value::Null),
        "pages": msg.get("page").cloned().unwrap_or(Value::Null),
        "doi": doi,
        "isbn": Value::Null,
        "url": Value::Null,
        "type": msg.get("type").cloned().unwrap_or(Value::Null),
        "score": Value::Null,
        "confidence": Value::Null,
        "match_reasons": [],
    })
}

fn search_crossref_candidates(
    client: &Client,
    ref_obj: &Value,
    llm_item: Option<&Value>,
    field_keys: &[String],
    max_results: usize,
) -> Vec<Value> {
    let doi = get_field_value(ref_obj, llm_item, "doi");
    let title = get_field_value(ref_obj, llm_item, "title");
    let author = get_field_value(ref_obj, llm_item, "author");
    let year = get_field_value(ref_obj, llm_item, "year");
    let has = |k: &str| field_keys.iter().any(|f| f == k);
    let rows_s = max_results.to_string();

    // Strategy 1: DOI lookup
    if has("doi") {
        if let Some(d) = doi.as_deref() {
            let url = format!("{}{}", CROSSREF_WORKS_URL, urlencode_segment(d));
            if let Some(data) = get_json(client, &url, &[], None) {
                if let Some(msg) = data.get("message") {
                    if msg.is_object() {
                        return vec![crossref_message_to_candidate(msg)];
                    }
                }
            }
        }
    }

    // Strategy 2: title + author + year
    if let (Some(t), Some(a), Some(y)) = (title.as_deref(), author.as_deref(), year.as_deref()) {
        if (has("title") || has("book_title")) && has("author") && has("year") {
            let surname = a.split_whitespace().last().unwrap_or("").trim_end_matches('.');
            let q = if surname.chars().count() >= 2 {
                format!("{} {}", t, surname)
            } else {
                t.to_string()
            };
            let filter = format!("year:{}", y);
            if let Some(data) = get_json(
                client,
                CROSSREF_SEARCH_URL,
                &[("query", q.as_str()), ("rows", rows_s.as_str()), ("filter", filter.as_str())],
                None,
            ) {
                let cands: Vec<Value> = data
                    .get("message")
                    .and_then(|m| m.get("items"))
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().take(max_results).map(crossref_message_to_candidate).collect())
                    .unwrap_or_default();
                if !cands.is_empty() {
                    return cands;
                }
            }
        }
    }

    // Strategy 3: title only
    if let Some(t) = title.as_deref() {
        if has("title") || has("book_title") {
            if let Some(data) = get_json(
                client,
                CROSSREF_SEARCH_URL,
                &[("query", t), ("rows", rows_s.as_str())],
                None,
            ) {
                return data
                    .get("message")
                    .and_then(|m| m.get("items"))
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().take(max_results).map(crossref_message_to_candidate).collect())
                    .unwrap_or_default();
            }
        }
    }
    Vec::new()
}

// ── PubMed ──────────────────────────────────────────────────────────────

pub fn pubmed_summary_to_candidate(pmid: &str, summary: &Value) -> Value {
    let doi = summary
        .get("articleids")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|a| a.get("idtype").and_then(|v| v.as_str()) == Some("doi"))
                .and_then(|a| a.get("value").and_then(|v| v.as_str()))
        });
    let authors: Vec<String> = summary
        .get("authors")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(|v| v.as_str()))
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    let year = summary
        .get("pubdate")
        .and_then(|v| v.as_str())
        .and_then(parse_year);

    json!({
        "candidate_id": format!("pubmed:{}", pmid),
        "source": "pubmed",
        "title": summary.get("title").cloned().unwrap_or(Value::Null),
        "authors": authors,
        "year": year,
        "journal": summary.get("source").cloned().unwrap_or(Value::Null),
        "publisher": Value::Null,
        "volume": summary.get("volume").cloned().unwrap_or(Value::Null),
        "issue": summary.get("issue").cloned().unwrap_or(Value::Null),
        "pages": summary.get("pages").cloned().unwrap_or(Value::Null),
        "doi": doi,
        "isbn": Value::Null,
        "url": Value::Null,
        "type": Value::Null,
        "score": Value::Null,
        "confidence": Value::Null,
        "match_reasons": [],
    })
}

fn pubmed_esearch(client: &Client, query: &str, api_key: Option<&str>, retmax: usize) -> Vec<String> {
    let retmax_s = retmax.to_string();
    let mut params = vec![
        ("db", "pubmed"),
        ("term", query),
        ("retmode", "json"),
        ("retmax", retmax_s.as_str()),
    ];
    if let Some(k) = api_key {
        params.push(("api_key", k));
    }
    let Some(data) = get_json(client, ESEARCH_URL, &params, None) else {
        return Vec::new();
    };
    data.get("esearchresult")
        .and_then(|r| r.get("idlist"))
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

fn pubmed_fetch_candidate(client: &Client, pmid: &str, api_key: Option<&str>) -> Option<Value> {
    let mut params = vec![("db", "pubmed"), ("id", pmid), ("retmode", "json")];
    if let Some(k) = api_key {
        params.push(("api_key", k));
    }
    let data = get_json(client, ESUMMARY_URL, &params, None)?;
    let result = data.get("result")?;
    let uid = result
        .get("uids")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|v| v.as_str())?;
    let summary = result.get(uid)?;
    Some(pubmed_summary_to_candidate(pmid, summary))
}

fn search_pubmed_candidates(
    client: &Client,
    ref_obj: &Value,
    llm_item: Option<&Value>,
    field_keys: &[String],
    max_results: usize,
) -> Vec<Value> {
    let doi = get_field_value(ref_obj, llm_item, "doi");
    let title = get_field_value(ref_obj, llm_item, "title")
        .or_else(|| get_field_value(ref_obj, llm_item, "book_title"));
    let author = get_field_value(ref_obj, llm_item, "author");
    let year = get_field_value(ref_obj, llm_item, "year");
    let has = |k: &str| field_keys.iter().any(|f| f == k);
    let api_key = resolve_secret(None, None, Some("NCBI_API_KEY"));

    if has("doi") {
        if let Some(d) = doi.as_deref() {
            let term = format!("{}[doi]", d);
            if let Some(pmid) = pubmed_esearch(client, &term, api_key.as_deref(), 1).into_iter().next() {
                if let Some(c) = pubmed_fetch_candidate(client, &pmid, api_key.as_deref()) {
                    return vec![c];
                }
            }
        }
    }
    if let (Some(t), Some(a), Some(y)) = (title.as_deref(), author.as_deref(), year.as_deref()) {
        if (has("title") || has("book_title")) && has("author") && has("year") {
            let term = format!("\"{}\"[ti] AND {}[au] AND {}[dp]", t, a, y);
            let cands: Vec<Value> = pubmed_esearch(client, &term, api_key.as_deref(), max_results)
                .into_iter()
                .filter_map(|pmid| pubmed_fetch_candidate(client, &pmid, api_key.as_deref()))
                .collect();
            if !cands.is_empty() {
                return cands.into_iter().take(max_results).collect();
            }
        }
    }
    if let Some(t) = title.as_deref() {
        if has("title") || has("book_title") {
            let term = format!("\"{}\"[ti]", t);
            return pubmed_esearch(client, &term, api_key.as_deref(), max_results)
                .into_iter()
                .filter_map(|pmid| pubmed_fetch_candidate(client, &pmid, api_key.as_deref()))
                .take(max_results)
                .collect();
        }
    }
    Vec::new()
}

// ── Google Books ────────────────────────────────────────────────────────

fn search_gb_candidates(
    client: &Client,
    ref_obj: &Value,
    llm_item: Option<&Value>,
    field_keys: &[String],
    max_results: usize,
    api_key: Option<&str>,
) -> Vec<Value> {
    let rp = ref_obj.get("parsed").unwrap_or(&Value::Null);
    let raw_text = ref_obj.get("raw_text").and_then(|v| v.as_str()).unwrap_or("");
    let book_title = get_field_value(ref_obj, llm_item, "book_title").unwrap_or_default();
    let title = get_field_value(ref_obj, llm_item, "title").unwrap_or_default();
    let author = get_field_value(ref_obj, llm_item, "author").unwrap_or_default();
    let publisher = get_field_value(ref_obj, llm_item, "publisher").unwrap_or_default();
    let isbn = get_field_value(ref_obj, llm_item, "isbn")
        .or_else(|| gb_extract_isbn(raw_text))
        .unwrap_or_default();
    let ref_year = get_field_value(ref_obj, llm_item, "year")
        .and_then(|y| y.parse::<i64>().ok())
        .or_else(|| rp.get("year").and_then(|v| v.as_i64()));
    let has = |k: &str| field_keys.iter().any(|f| f == k);

    let all_qs = gb_build_queries(&book_title, &title, &publisher, &isbn, &author);
    let filtered_qs: Vec<(String, &'static str)> = all_qs
        .into_iter()
        .filter(|(_, qt)| match *qt {
            "isbn" => has("isbn"),
            "book_title_author" => has("book_title") && has("author"),
            "book_title_publisher" => has("book_title") && has("publisher"),
            "book_title" => has("book_title"),
            "title_author" => has("title") && has("author"),
            "title" => has("title"),
            "free_text_title_author" | "free_text_title" => has("title") || has("book_title"),
            _ => true,
        })
        .collect();

    let max_s = max_results.to_string();
    let mut raw_cands = Vec::new();
    for (q, _) in filtered_qs {
        let mut params = vec![("q", q.as_str()), ("maxResults", max_s.as_str())];
        if let Some(k) = api_key {
            params.push(("key", k));
        }
        if let Some(data) = get_json(client, GOOGLE_BOOKS_URL, &params, None) {
            if let Some(arr) = data.get("items").and_then(|v| v.as_array()) {
                if !arr.is_empty() {
                    raw_cands = arr.iter().take(max_results).map(gb_extract_volume).collect();
                    break;
                }
            }
        }
    }

    let ref_title = if !book_title.is_empty() { &book_title } else { &title };
    let mut cands: Vec<Value> = raw_cands
        .into_iter()
        .map(|ext| {
            let scored = gb_score_candidate(&ext, ref_title, &author, ref_year, &publisher, &isbn);
            let gid = ext.get("google_books_id").and_then(|v| v.as_str()).unwrap_or("");
            let isbn_val = ext
                .get("isbn_13")
                .filter(|v| !v.is_null())
                .or_else(|| ext.get("isbn_10").filter(|v| !v.is_null()))
                .cloned()
                .unwrap_or(Value::Null);
            let (cand_year, score, confidence, reasons) = match scored.as_ref() {
                Some(s) => (
                    s.get("cand_year").cloned().unwrap_or(Value::Null),
                    s.get("score").cloned().unwrap_or(Value::Null),
                    s.get("confidence").cloned().unwrap_or(Value::Null),
                    s.get("match_reasons").cloned().unwrap_or_else(|| json!([])),
                ),
                None => (
                    ext.get("publishedDate")
                        .and_then(|v| v.as_str())
                        .and_then(parse_year)
                        .map(|y| json!(y))
                        .unwrap_or(Value::Null),
                    Value::Null,
                    Value::Null,
                    json!([]),
                ),
            };
            json!({
                "candidate_id": format!("google_books:{}", gid),
                "source": "google_books",
                "title": ext.get("title").cloned().unwrap_or(Value::Null),
                "authors": ext.get("authors").cloned().unwrap_or_else(|| json!([])),
                "year": cand_year,
                "journal": Value::Null,
                "publisher": ext.get("publisher").cloned().unwrap_or(Value::Null),
                "volume": Value::Null,
                "issue": Value::Null,
                "pages": Value::Null,
                "doi": Value::Null,
                "isbn": isbn_val,
                "url": ext.get("infoLink").cloned().unwrap_or(Value::Null),
                "type": "book",
                "score": score,
                "confidence": confidence,
                "match_reasons": reasons,
            })
        })
        .collect();

    cands.sort_by(|a, b| {
        let sa = a.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let sb = b.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
        sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
    });
    cands.into_iter().take(max_results).collect()
}

// ── Semantic Scholar ────────────────────────────────────────────────────

pub fn ss_paper_to_candidate(paper: &Value) -> Value {
    let authors: Vec<String> = paper
        .get("authors")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(|v| v.as_str()))
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    let jinfo = paper.get("journal");
    let doi = paper
        .get("externalIds")
        .and_then(|e| e.get("DOI"))
        .cloned()
        .unwrap_or(Value::Null);
    let paper_id = paper.get("paperId").and_then(|v| v.as_str()).unwrap_or("");
    let url = paper
        .get("url")
        .and_then(|v| v.as_str())
        .map(String::from)
        .or_else(|| {
            if !paper_id.is_empty() {
                Some(format!("https://api.semanticscholar.org/paper/{}", paper_id))
            } else {
                None
            }
        });
    let pub_type = paper
        .get("publicationTypes")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or(Value::Null);
    let cand_id = if !paper_id.is_empty() {
        format!("semantic_scholar:{}", paper_id)
    } else {
        "semantic_scholar:unknown".to_string()
    };

    json!({
        "candidate_id": cand_id,
        "source": "semantic_scholar",
        "title": paper.get("title").cloned().unwrap_or(Value::Null),
        "authors": authors,
        "year": paper.get("year").cloned().unwrap_or(Value::Null),
        "journal": jinfo.and_then(|j| j.get("name")).cloned().unwrap_or(Value::Null),
        "publisher": Value::Null,
        "volume": jinfo.and_then(|j| j.get("volume")).cloned().unwrap_or(Value::Null),
        "issue": Value::Null,
        "pages": jinfo.and_then(|j| j.get("pages")).cloned().unwrap_or(Value::Null),
        "doi": doi,
        "isbn": Value::Null,
        "url": url,
        "type": pub_type,
        "score": Value::Null,
        "confidence": Value::Null,
        "match_reasons": [],
    })
}

fn search_ss_candidates(
    client: &Client,
    ref_obj: &Value,
    llm_item: Option<&Value>,
    field_keys: &[String],
    max_results: usize,
    api_key: Option<&str>,
) -> Vec<Value> {
    let title = get_field_value(ref_obj, llm_item, "title")
        .or_else(|| get_field_value(ref_obj, llm_item, "book_title"));
    let author = get_field_value(ref_obj, llm_item, "author");
    let year = get_field_value(ref_obj, llm_item, "year");
    let doi = get_field_value(ref_obj, llm_item, "doi");
    let has = |k: &str| field_keys.iter().any(|f| f == k);
    let has_title = has("title") || has("book_title");
    let limit_s = max_results.to_string();
    let mut headers = reqwest::header::HeaderMap::new();
    if let Some(k) = api_key {
        if let Ok(val) = reqwest::header::HeaderValue::from_str(k) {
            headers.insert("x-api-key", val);
        }
    }
    let headers_opt = if headers.is_empty() {
        None
    } else {
        Some(headers)
    };

    let fetch = |q: &str| -> Vec<Value> {
        let Some(data) = get_json(
            client,
            SS_SEARCH_URL,
            &[("query", q), ("limit", limit_s.as_str()), ("fields", SS_FIELDS)],
            headers_opt.clone(),
        ) else {
            return Vec::new();
        };
        data.get("data")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().map(ss_paper_to_candidate).collect())
            .unwrap_or_default()
    };

    // Strategy 1: title + author + year (post-filter ±2y)
    if let (Some(t), Some(a), Some(y)) = (title.as_deref(), author.as_deref(), year.as_deref()) {
        if has_title && has("author") && has("year") {
            let ref_y = y.parse::<i64>().ok();
            let q = format!("\"{}\" {}", t, a);
            let cands: Vec<Value> = fetch(&q)
                .into_iter()
                .filter(|c| match (ref_y, c.get("year").and_then(|v| v.as_i64())) {
                    (Some(ry), Some(cy)) => (cy - ry).abs() <= 2,
                    _ => true,
                })
                .collect();
            if !cands.is_empty() {
                return cands.into_iter().take(max_results).collect();
            }
        }
    }
    // Strategy 2: title + author
    if let (Some(t), Some(a)) = (title.as_deref(), author.as_deref()) {
        if has_title && has("author") {
            let q = format!("\"{}\" {}", t, a);
            let cands = fetch(&q);
            if !cands.is_empty() {
                return cands.into_iter().take(max_results).collect();
            }
        }
    }
    // Strategy 3: title only (prepend DOI exact match if known)
    if let Some(t) = title.as_deref() {
        if has_title {
            let q = format!("\"{}\"", t);
            let mut cands = fetch(&q);
            if let Some(d) = doi.as_deref() {
                let d_low = d.to_lowercase();
                if let Some(pos) = cands.iter().position(|c| {
                    c.get("doi")
                        .and_then(|v| v.as_str())
                        .is_some_and(|cd| cd.to_lowercase() == d_low)
                }) {
                    let matched = cands.remove(pos);
                    cands.insert(0, matched);
                }
            }
            return cands.into_iter().take(max_results).collect();
        }
    }
    Vec::new()
}

// ── CiNii Research ──────────────────────────────────────────────────────

pub fn cinii_graph_to_candidates(
    data: &Value,
    title: Option<&str>,
    author: Option<&str>,
    year: Option<&str>,
    max_results: usize,
) -> Vec<Value> {
    let mut out = Vec::new();
    let Some(graph) = data.get("@graph").and_then(|v| v.as_array()) else {
        return out;
    };
    for item in graph {
        let is_resource = match item.get("@type") {
            Some(Value::String(s)) => s.contains("bibliographicResource"),
            Some(Value::Array(arr)) => arr
                .iter()
                .filter_map(|x| x.as_str())
                .any(|s| s.contains("bibliographicResource")),
            _ => false,
        };
        if !is_resource {
            continue;
        }
        let c_title = pick_first_str(item.get("dc:title"));
        let c_authors: Vec<String> = match item.get("dc:creator") {
            Some(Value::Array(arr)) => arr
                .iter()
                .filter_map(|x| x.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect(),
            Some(Value::String(s)) if !s.trim().is_empty() => vec![s.trim().to_string()],
            _ => Vec::new(),
        };
        let date_str = pick_first_str(item.get("prism:publicationDate"))
            .or_else(|| pick_first_str(item.get("dc:date")))
            .unwrap_or_default();
        let c_year = parse_year(&date_str);
        let c_journal = pick_first_str(item.get("prism:publicationName"))
            .or_else(|| pick_first_str(item.get("dc:source")));
        let c_doi = pick_first_str(item.get("dc:identifier")).filter(|d| d.starts_with("10."));
        let crid = item
            .get("@id")
            .and_then(|v| v.as_str())
            .and_then(|id| id.rsplit_once("crid/").map(|(_, rest)| rest.trim_end_matches(".json").trim_matches('#').to_string()));
        let cand_id = match crid.as_deref() {
            Some(id) if !id.is_empty() => format!("cinii:{}", id),
            _ => format!("cinii:{}", c_title.as_deref().unwrap_or("")),
        };

        let mut reasons: Vec<&'static str> = Vec::new();
        if let (Some(ct), Some(rt)) = (c_title.as_deref(), title) {
            let t1 = ct.to_lowercase();
            let t2 = rt.to_lowercase();
            let t1 = t1.trim();
            let t2 = t2.trim();
            if t1 == t2 {
                reasons.push("title_exact");
            } else if t1.contains(t2) || t2.contains(t1) {
                reasons.push("title_contains");
            } else {
                let w1: std::collections::HashSet<&str> = t1.split_whitespace().collect();
                let w2: std::collections::HashSet<&str> = t2.split_whitespace().collect();
                if !w1.is_empty() && !w2.is_empty() {
                    let jac = w1.intersection(&w2).count() as f64 / w1.union(&w2).count() as f64;
                    if jac >= 0.7 {
                        reasons.push("title_fuzzy");
                    }
                }
            }
        }
        if let Some(au) = author {
            let au_low = au.to_lowercase();
            if c_authors.iter().any(|ca| {
                let cl = ca.to_lowercase();
                cl.contains(&au_low) || au_low.contains(&cl)
            }) {
                reasons.push("author_match");
            }
        }
        if let (Some(ry), Some(cy)) = (year, c_year) {
            if ry == cy.to_string() {
                reasons.push("year_match");
            }
        }
        let confidence = if reasons.len() >= 2 {
            "high"
        } else if !reasons.is_empty() {
            "medium"
        } else {
            "low"
        };

        out.push(json!({
            "candidate_id": cand_id,
            "source": "cinii",
            "title": c_title,
            "authors": c_authors,
            "year": c_year,
            "journal": c_journal,
            "publisher": Value::Null,
            "volume": pick_first_str(item.get("prism:volume")),
            "issue": pick_first_str(item.get("prism:number")),
            "pages": pick_first_str(item.get("prism:startingPage")),
            "doi": c_doi,
            "isbn": Value::Null,
            "url": crid.as_deref().map(|id| format!("https://cir.nii.ac.jp/crid/{}", id)),
            "type": pick_first_str(item.get("dc:type")).unwrap_or_else(|| "article".to_string()),
            "score": Value::Null,
            "confidence": confidence,
            "match_reasons": reasons,
        }));
        if out.len() >= max_results {
            break;
        }
    }
    out
}

fn search_cinii_candidates(
    client: &Client,
    ref_obj: &Value,
    llm_item: Option<&Value>,
    max_results: usize,
    appid: Option<&str>,
) -> Vec<Value> {
    let Some(id) = appid.filter(|s| !s.trim().is_empty()) else {
        return Vec::new();
    };
    let title = get_field_value(ref_obj, llm_item, "title")
        .or_else(|| get_field_value(ref_obj, llm_item, "book_title"));
    let author = get_field_value(ref_obj, llm_item, "author");
    let year = get_field_value(ref_obj, llm_item, "year");
    let mut parts = Vec::new();
    if let Some(t) = title.as_deref() {
        parts.push(t);
    }
    if let Some(a) = author.as_deref() {
        parts.push(a);
    }
    if let Some(y) = year.as_deref() {
        parts.push(y);
    }
    let query = parts.into_iter().take(3).collect::<Vec<_>>().join(" ");
    if query.trim().is_empty() {
        return Vec::new();
    }
    let count_s = max_results.to_string();
    let Some(data) = get_json(
        client,
        CINII_OPENSEARCH_URL,
        &[("appid", id), ("format", "json"), ("q", query.as_str()), ("count", count_s.as_str())],
        None,
    ) else {
        return Vec::new();
    };
    cinii_graph_to_candidates(
        &data,
        title.as_deref(),
        author.as_deref(),
        year.as_deref(),
        max_results,
    )
}

// ── Public entry point ──────────────────────────────────────────────────

pub fn search_manual(
    project_dir: &Path,
    reference_id: &str,
    source: &str,
    fields_str: &str,
    max_results: usize,
    api_key: Option<&str>,
) -> Result<Vec<Value>, String> {
    let field_keys: Vec<String> = fields_str
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let ref_obj = load_ref(project_dir, reference_id)?.ok_or_else(|| {
        format!("Reference {} not found in references_split.json", reference_id)
    })?;
    let llm_item = load_llm_item(project_dir, reference_id);
    let client = build_client(30).map_err(|e| e.message().to_string())?;

    let cands = match source {
        "crossref" => search_crossref_candidates(&client, &ref_obj, llm_item.as_ref(), &field_keys, max_results),
        "pubmed" => search_pubmed_candidates(&client, &ref_obj, llm_item.as_ref(), &field_keys, max_results),
        "google_books" => search_gb_candidates(&client, &ref_obj, llm_item.as_ref(), &field_keys, max_results, api_key),
        "semantic_scholar" => search_ss_candidates(&client, &ref_obj, llm_item.as_ref(), &field_keys, max_results, api_key),
        "cinii" => search_cinii_candidates(&client, &ref_obj, llm_item.as_ref(), max_results, api_key),
        _ => return Err(format!("Unknown source: {}", source)),
    };
    Ok(cands)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fields_hash_deterministic_and_8_chars() {
        let h1 = fields_hash("crossref", "title,author,year");
        let h2 = fields_hash("crossref", "title,author,year");
        let h3 = fields_hash("pubmed", "title,author,year");
        assert_eq!(h1.len(), 8);
        assert_eq!(h1, h2);
        assert_ne!(h1, h3);
    }

    #[test]
    fn test_get_field_value_prefers_llm() {
        let ref_obj = json!({
            "parsed": {"title": "Old Title", "authors": ["Smith, J."], "year": 2020}
        });
        let llm = json!({
            "parsed": {"title": "New Title", "authors": ["Tanaka T."], "year": 2021, "book_title": "Handbook"}
        });
        assert_eq!(get_field_value(&ref_obj, Some(&llm), "title").as_deref(), Some("New Title"));
        assert_eq!(get_field_value(&ref_obj, Some(&llm), "author").as_deref(), Some("Tanaka"));
        assert_eq!(get_field_value(&ref_obj, Some(&llm), "year").as_deref(), Some("2021"));
        assert_eq!(get_field_value(&ref_obj, Some(&llm), "book_title").as_deref(), Some("Handbook"));
        assert_eq!(get_field_value(&ref_obj, None, "author").as_deref(), Some("Smith"));
    }

    #[test]
    fn test_candidate_converters() {
        let cr = crossref_message_to_candidate(&json!({
            "title": ["Test Study"],
            "author": [{"family": "Doe", "given": "Jane"}],
            "published-print": {"date-parts": [[2022, 5]]},
            "container-title": ["Nature"],
            "DOI": "10.1038/test",
            "volume": "10",
            "issue": "2",
            "page": "1-9",
            "type": "journal-article"
        }));
        assert_eq!(cr["candidate_id"], "crossref:10.1038/test");
        assert_eq!(cr["year"], 2022);
        assert_eq!(cr["authors"], json!(["Doe Jane"]));

        let pm = pubmed_summary_to_candidate("12345", &json!({
            "title": "PubMed Study",
            "authors": [{"name": "Smith J"}],
            "pubdate": "2023 Jan",
            "source": "J Med",
            "articleids": [{"idtype": "doi", "value": "10.1000/pm"}]
        }));
        assert_eq!(pm["candidate_id"], "pubmed:12345");
        assert_eq!(pm["doi"], "10.1000/pm");
        assert_eq!(pm["year"], 2023);

        let ss = ss_paper_to_candidate(&json!({
            "paperId": "abc123",
            "title": "SS Study",
            "authors": [{"name": "Alice"}],
            "year": 2024,
            "externalIds": {"DOI": "10.1000/ss"},
            "publicationTypes": ["JournalArticle"]
        }));
        assert_eq!(ss["candidate_id"], "semantic_scholar:abc123");
        assert_eq!(ss["type"], "JournalArticle");

        let cn = cinii_graph_to_candidates(
            &json!({
                "@graph": [{
                    "@id": "https://cir.nii.ac.jp/crid/111222333",
                    "@type": "bibo:bibliographicResource",
                    "dc:title": "日本語論文",
                    "dc:creator": ["山田太郎"],
                    "prism:publicationDate": "2021-04",
                    "dc:identifier": "10.1000/cn"
                }]
            }),
            Some("日本語論文"),
            Some("山田"),
            Some("2021"),
            5,
        );
        assert_eq!(cn.len(), 1);
        assert_eq!(cn[0]["candidate_id"], "cinii:111222333");
        assert_eq!(cn[0]["confidence"], "high");
        assert_eq!(cn[0]["doi"], "10.1000/cn");
    }
}
