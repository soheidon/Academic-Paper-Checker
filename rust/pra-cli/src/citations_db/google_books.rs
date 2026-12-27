//! Google Books API candidate search client (`citations/google_books.py`).
//!
//! Full parity with Python schema:
//! - Strict book-candidate detection (publisher/ISBN/edited-book signal required)
//! - Prioritized multi-query fallback (ISBN -> book_title+author -> book_title+publisher
//!   -> title+author -> book_title -> title -> free-text terms)
//! - Weighted scoring (title 0.35, author 0.25, year 0.20, publisher 0.15, isbn 0.05)
//! - Filtering below 0.30 and publisher-only matches, sorted descending by score
//! - Full item & candidate schema (`query_used`, `query_type`, `total_results_found`,
//!   `google_books_id`, `subtitle`, `isbn_10`, `isbn_13`, `description`, `page_count`,
//!   `info_link`, `score`, `confidence`, `match_reasons`, `ref_year`, `cand_year`, `year_diff`)

use std::collections::HashMap;
use std::thread;
use std::time::Duration;

use regex::Regex;
use reqwest::blocking::Client;
use serde_json::{json, Value};

use crate::citations_db::{clean_text, jaccard_similarity, normalize_for_compare};
use crate::http_client::{build_client, get_text_with_retry};

const GOOGLE_BOOKS_URL: &str = "https://www.googleapis.com/books/v1/volumes";
const REQUEST_DELAY_MS: u64 = 1500;
const MAX_RETRIES: usize = 2; // 1 initial + 2 retries = 3 total attempts
const MAX_QUERY_LEN: usize = 200;

const PUBLISHER_KEYWORDS: &[&str] = &[
    "press", "university", "oxford", "cambridge", "sage", "routledge",
    "springer", "wiley", "elsevier", "mcgraw-hill", "pearson", "guilford",
    "harvard", "princeton", "chicago", "palgrave", "macmillan", "basic books",
    "westview", "lippincott", "cengage", "american psychological association",
    "apa", "jossey-bass", "academic press", "norton", "bloomsbury", "thieme",
    "saunders", "butterworth", "heinemann", "jessica kingsley",
];

fn extract_publisher_from_title(title: &str) -> Option<(String, bool, String)> {
    let t = title.trim();
    let re = Regex::new(r"\s*\(([^)]+)\)\s*$").unwrap();
    let caps = re.captures(t)?;
    let paren = caps.get(1)?.as_str().trim();
    let lower = paren.to_lowercase();
    let has_pub = PUBLISHER_KEYWORDS.iter().any(|k| lower.contains(k));
    let has_eds = Regex::new(r"(?i)\beds?\.\b").unwrap().is_match(paren);
    let has_year = Regex::new(r"\b\d{4}\b").unwrap().is_match(paren);
    if (!has_pub && !has_eds) || (!has_pub && !has_eds && has_year) {
        return None;
    }
    let start = caps.get(0)?.start();
    Some((paren.to_string(), has_eds, t[..start].trim().to_string()))
}

pub fn extract_isbn(raw_text: &str) -> Option<String> {
    let re = Regex::new(r"\b(\d{13}|\d{9}[\dXx])\b").unwrap();
    re.find(raw_text).map(|m| m.as_str().to_string())
}

fn has_edited_marker(raw_text: &str) -> bool {
    const PATS: &[&str] = &[
        r"(?i)\beds?\.?\b",
        r"(?i)\beditors?\b",
        r"(?i)\bedited\s+by\b",
        r"(?i)\bherausgegeben\b",
        r"\bHg\.\b",
    ];
    PATS.iter()
        .any(|p| Regex::new(p).map(|re| re.is_match(raw_text)).unwrap_or(false))
}

const BOOK_PUBLICATION_TYPES: &[&str] = &[
    "book",
    "edited_book",
    "book_chapter",
    "manual",
    "report",
];

/// Strict book candidate check matching Python `_is_book_candidate`.
pub fn is_book_like(ref_obj: &Value, llm_item: Option<&Value>) -> bool {
    let parsed = ref_obj.get("parsed").unwrap_or(&Value::Null);
    let raw_text = ref_obj.get("raw_text").and_then(|v| v.as_str()).unwrap_or("");
    let title = parsed.get("title").and_then(|v| v.as_str()).unwrap_or("");

    // LLM-based check (matches Python `_is_book_candidate`)
    if let Some(li) = llm_item {
        let lp = li.get("parsed");
        let lf = li.get("flags");
        let likely_book = lf
            .and_then(|f| f.get("likely_book"))
            .and_then(|v| v.as_bool())
            == Some(true);
        let pub_type_is_book = lp
            .and_then(|p| p.get("publication_type"))
            .and_then(|v| v.as_str())
            .is_some_and(|t| BOOK_PUBLICATION_TYPES.contains(&t));
        let has_llm_book_title = lp
            .and_then(|p| p.get("book_title"))
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.trim().is_empty());
        let has_llm_publisher = lp
            .and_then(|p| p.get("publisher"))
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.trim().is_empty());

        if likely_book || pub_type_is_book || has_llm_book_title || has_llm_publisher {
            let llm_title = lp
                .and_then(|p| p.get("book_title").or_else(|| p.get("title")))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if !llm_title.trim().is_empty() {
                return true;
            }
        }
    }

    // Rule-based fallback: DOI presence strongly suggests a journal article
    if parsed
        .get("doi")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty())
    {
        return false;
    }

    let lp = llm_item.and_then(|li| li.get("parsed"));
    let mut has_publisher = lp
        .and_then(|p| p.get("publisher"))
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty());
    let mut has_isbn = lp
        .and_then(|p| p.get("isbn"))
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty());
    let mut is_edited = has_edited_marker(raw_text);
    let mut book_title = lp
        .and_then(|p| p.get("book_title").or_else(|| p.get("title")))
        .and_then(|v| v.as_str())
        .unwrap_or(title)
        .to_string();

    if let Some((_pub_name, ed, clean)) = extract_publisher_from_title(title) {
        has_publisher = true;
        if ed {
            is_edited = true;
        }
        if !clean.is_empty() {
            book_title = clean;
        }
    }
    if extract_isbn(raw_text).is_some() {
        has_isbn = true;
    }

    if !(has_publisher || has_isbn || is_edited) {
        return false;
    }
    !book_title.trim().is_empty()
}

fn truncate_query(text: &str) -> String {
    let t = text.trim();
    if t.chars().count() <= MAX_QUERY_LEN {
        return t.to_string();
    }
    let prefix: String = t.chars().take(MAX_QUERY_LEN).collect();
    if let Some(pos) = prefix.rfind(' ') {
        if pos > MAX_QUERY_LEN / 2 {
            return prefix[..pos].to_string();
        }
    }
    prefix
}

fn first_author_surname(authors: &[String]) -> String {
    let Some(first) = authors.first() else {
        return String::new();
    };
    let cap_re = Regex::new(r"^[A-Z][a-z]{2,}").unwrap();
    let cleaned = first.replace(',', " ");
    for part in cleaned.split_whitespace() {
        if cap_re.is_match(part) {
            return part.to_string();
        }
    }
    cleaned.split_whitespace().next().unwrap_or("").to_string()
}

pub fn build_queries(
    book_title: &str,
    title: &str,
    publisher: &str,
    isbn: &str,
    first_author: &str,
) -> Vec<(String, &'static str)> {
    let mut qs = Vec::new();
    if !isbn.is_empty() {
        qs.push((format!("isbn:{}", isbn), "isbn"));
    }
    if !book_title.is_empty() && !first_author.is_empty() {
        qs.push((
            format!("intitle:\"{}\" inauthor:\"{}\"", truncate_query(book_title), first_author),
            "book_title_author",
        ));
    }
    if !book_title.is_empty() && !publisher.is_empty() {
        qs.push((
            format!("intitle:\"{}\" inpublisher:\"{}\"", truncate_query(book_title), truncate_query(publisher)),
            "book_title_publisher",
        ));
    }
    if !title.is_empty() && !first_author.is_empty() {
        qs.push((
            format!("intitle:\"{}\" inauthor:\"{}\"", truncate_query(title), first_author),
            "title_author",
        ));
    }
    if !book_title.is_empty() {
        qs.push((format!("intitle:\"{}\"", truncate_query(book_title)), "book_title"));
    }
    if !title.is_empty() {
        qs.push((format!("intitle:\"{}\"", truncate_query(title)), "title"));
    }
    if !book_title.is_empty() {
        let words: Vec<&str> = book_title.split_whitespace().filter(|w| w.chars().count() > 3).collect();
        if words.len() >= 2 {
            let terms = words.iter().take(4).map(|w| format!("intitle:{}", w)).collect::<Vec<_>>().join(" ");
            if !first_author.is_empty() {
                qs.push((format!("{} inauthor:\"{}\"", terms, first_author), "free_text_title_author"));
            } else {
                qs.push((terms, "free_text_title"));
            }
        }
    }
    qs
}

pub fn extract_volume_candidate(item: &Value) -> Value {
    let info = item.get("volumeInfo").unwrap_or(&Value::Null);
    let authors: Vec<String> = info
        .get("authors")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();

    let mut isbn_10 = Value::Null;
    let mut isbn_13 = Value::Null;
    if let Some(ids) = info.get("industryIdentifiers").and_then(|v| v.as_array()) {
        for id in ids {
            match id.get("type").and_then(|v| v.as_str()) {
                Some("ISBN_10") => isbn_10 = id.get("identifier").cloned().unwrap_or(Value::Null),
                Some("ISBN_13") => isbn_13 = id.get("identifier").cloned().unwrap_or(Value::Null),
                _ => {}
            }
        }
    }

    let categories = info
        .get("categories")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let industry_identifiers = info
        .get("industryIdentifiers")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    json!({
        "google_books_id": item.get("id").cloned().unwrap_or(Value::Null),
        "title": clean_text(info.get("title").and_then(|v| v.as_str()).unwrap_or("")),
        "subtitle": info.get("subtitle").and_then(|v| v.as_str()).map(clean_text).unwrap_or_default(),
        "authors": authors,
        "publisher": info.get("publisher").cloned().unwrap_or(Value::Null),
        "publishedDate": info.get("publishedDate").cloned().unwrap_or(Value::Null),
        "isbn_10": isbn_10,
        "isbn_13": isbn_13,
        "industryIdentifiers": industry_identifiers,
        "description": info.get("description").cloned().unwrap_or(Value::Null),
        "pageCount": info.get("pageCount").cloned().unwrap_or(Value::Null),
        "categories": categories,
        "language": info.get("language").cloned().unwrap_or(Value::Null),
        "infoLink": info.get("infoLink").cloned().unwrap_or(Value::Null),
        "previewLink": info.get("previewLink").cloned().unwrap_or(Value::Null),
    })
}

pub fn score_candidate(
    cand: &Value,
    ref_title: &str,
    ref_first_author: &str,
    ref_year: Option<i64>,
    ref_publisher: &str,
    ref_isbn: &str,
) -> Option<Value> {
    let mut score = 0.0f64;
    let mut reasons: Vec<&'static str> = Vec::new();

    // 1. Title (weight 0.35)
    let cand_title = cand.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let mut title_score = 0.0;
    if !cand_title.is_empty() && !ref_title.is_empty() {
        let nc = normalize_for_compare(cand_title);
        let nr = normalize_for_compare(ref_title);
        if nc == nr {
            title_score = 1.0;
            reasons.push("title_exact");
        } else if nc.contains(&nr) || nr.contains(&nc) {
            title_score = 0.7;
            reasons.push("title_contains");
        } else {
            let jac = jaccard_similarity(&nc, &nr);
            if jac >= 0.8 {
                title_score = 0.7;
                reasons.push("title_fuzzy");
            } else if jac >= 0.5 {
                title_score = 0.4;
                reasons.push("title_partial");
            }
        }
    }
    score += title_score * 0.35;

    // 2. First author (weight 0.25)
    let ref_fa = ref_first_author.to_lowercase();
    let cand_authors: Vec<String> = cand
        .get("authors")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    let mut author_score = 0.0;
    if !ref_fa.is_empty() && !cand_authors.is_empty() {
        let first_low = cand_authors[0].to_lowercase().replace(',', " ");
        let parts: Vec<&str> = first_low.split_whitespace().collect();
        let last = parts.last().copied().unwrap_or("");
        let first = parts.first().copied().unwrap_or("");
        if ref_fa == last || ref_fa == first {
            author_score = 1.0;
            reasons.push("author_exact");
        } else if (!last.is_empty() && (ref_fa.contains(last) || last.contains(&ref_fa)))
            || (!first.is_empty() && (ref_fa.contains(first) || first.contains(&ref_fa)))
        {
            author_score = 0.7;
            reasons.push("author_exact");
        } else if cand_authors.iter().any(|ca| ca.to_lowercase().contains(&ref_fa)) {
            author_score = 0.5;
            reasons.push("author_partial");
        }
    }
    score += author_score * 0.25;

    // 3. Year (weight 0.20)
    let year_re = Regex::new(r"(\d{4})").unwrap();
    let cand_year = cand
        .get("publishedDate")
        .and_then(|v| v.as_str())
        .and_then(|s| year_re.find(s))
        .and_then(|m| m.as_str().parse::<i64>().ok());
    let mut year_score = 0.0;
    let mut year_diff: Option<i64> = None;
    if let (Some(ry), Some(cy)) = (ref_year, cand_year) {
        let diff = (ry - cy).abs();
        year_diff = Some(diff);
        if diff == 0 {
            year_score = 1.0;
            reasons.push("year_match");
        } else if diff == 1 {
            year_score = 0.7;
            reasons.push("year_near");
        } else if diff <= 2 {
            year_score = 0.4;
            reasons.push("year_near");
        } else if diff <= 5 {
            year_score = 0.2;
        } else {
            year_score = 0.05;
            reasons.push("year_mismatch");
            reasons.push("year_near");
        }
    }
    score += year_score * 0.20;

    // 4. Publisher (weight 0.15)
    let cand_pub = cand.get("publisher").and_then(|v| v.as_str()).unwrap_or("");
    let mut pub_score = 0.0;
    if !ref_publisher.is_empty() && !cand_pub.is_empty() {
        let np_ref = normalize_for_compare(ref_publisher);
        let np_cand = normalize_for_compare(cand_pub);
        if np_ref == np_cand {
            pub_score = 1.0;
            reasons.push("publisher_exact");
        } else if np_ref.contains(&np_cand) || np_cand.contains(&np_ref) {
            pub_score = 0.7;
            reasons.push("publisher_partial");
        }
    }
    score += pub_score * 0.15;

    // 5. ISBN (weight 0.05)
    let mut isbn_score = 0.0;
    if !ref_isbn.is_empty() {
        let clean_ref = ref_isbn.replace(['-', ' '], "");
        let i10 = cand.get("isbn_10").and_then(|v| v.as_str()).unwrap_or("").replace(['-', ' '], "");
        let i13 = cand.get("isbn_13").and_then(|v| v.as_str()).unwrap_or("").replace(['-', ' '], "");
        if (!i10.is_empty() && clean_ref == i10) || (!i13.is_empty() && clean_ref == i13) {
            isbn_score = 1.0;
            reasons.push("isbn_match");
        }
    }
    score += isbn_score * 0.05;

    let confidence = if score >= 0.85 || (isbn_score > 0.0 && score >= 0.5) {
        "high"
    } else if score >= 0.60 {
        "medium"
    } else if score >= 0.30 {
        "low"
    } else {
        return None;
    };

    // Filter publisher-only matches
    let has_ta = reasons.iter().any(|r| {
        matches!(
            *r,
            "title_exact"
                | "title_contains"
                | "title_fuzzy"
                | "title_partial"
                | "author_exact"
                | "author_partial"
        )
    });
    if !has_ta && !reasons.contains(&"isbn_match") {
        return None;
    }

    let mut entry = cand.clone();
    if let Some(obj) = entry.as_object_mut() {
        obj.insert("score".to_string(), json!((score * 1000.0).round() / 1000.0));
        obj.insert("confidence".to_string(), json!(confidence));
        obj.insert("match_reasons".to_string(), json!(reasons));
        obj.insert("ref_year".to_string(), json!(ref_year));
        obj.insert("cand_year".to_string(), json!(cand_year));
        obj.insert("year_diff".to_string(), json!(year_diff));
    }
    Some(entry)
}

fn run_query(
    client: &Client,
    q: &str,
    api_key: Option<&str>,
    max_results: usize,
) -> (u64, Vec<Value>) {
    let max_str = max_results.to_string();
    let mut query: Vec<(&str, &str)> = vec![("q", q), ("maxResults", max_str.as_str())];
    if let Some(k) = api_key {
        query.push(("key", k));
    }
    let Ok(body) = get_text_with_retry(client, GOOGLE_BOOKS_URL, &query, None, MAX_RETRIES) else {
        return (0, Vec::new());
    };
    let Ok(data) = serde_json::from_str::<Value>(&body) else {
        return (0, Vec::new());
    };
    let cands: Vec<Value> = data
        .get("items")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().take(max_results).map(extract_volume_candidate).collect())
        .unwrap_or_default();
    let total = cands.len() as u64;
    (total, cands)
}

pub fn search_google_books(
    references_split: &Value,
    llm_repairs: Option<&Value>,
    api_key: Option<&str>,
    max_results: usize,
) -> Result<Value, String> {
    let client = build_client(15).map_err(|e| e.message().to_string())?;
    let mut llm_map: HashMap<String, Value> = HashMap::new();
    if let Some(lr) = llm_repairs {
        if let Some(arr) = lr.get("items").and_then(|v| v.as_array()) {
            for it in arr {
                if let Some(rid) = it.get("reference_id").and_then(|v| v.as_str()) {
                    llm_map.insert(rid.to_string(), it.clone());
                }
            }
        }
    }

    let items = references_split
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let book_refs: Vec<(&Value, Option<&Value>)> = items
        .iter()
        .filter_map(|r| {
            let rid = r.get("reference_id").and_then(|v| v.as_str()).unwrap_or("?");
            let li = llm_map.get(rid);
            if is_book_like(r, li) {
                Some((r, li))
            } else {
                None
            }
        })
        .collect();

    if book_refs.is_empty() {
        return Ok(json!({
            "total_searched": 0,
            "candidate_count": 0,
            "no_candidate_count": 0,
            "items": [],
        }));
    }

    let mut out_items = Vec::new();
    let mut candidate_count = 0usize;
    let mut no_candidate_count = 0usize;

    for (i, (ref_obj, llm_item)) in book_refs.iter().enumerate() {
        let rid = ref_obj.get("reference_id").and_then(|v| v.as_str()).unwrap_or("?");
        let parsed = ref_obj.get("parsed").unwrap_or(&Value::Null);
        let raw_text = ref_obj.get("raw_text").and_then(|v| v.as_str()).unwrap_or("");
        let lp = llm_item.and_then(|li| li.get("parsed"));

        let title_raw = parsed.get("title").and_then(|v| v.as_str()).unwrap_or("");
        let mut book_title = lp
            .and_then(|p| p.get("book_title").or_else(|| p.get("title")))
            .and_then(|v| v.as_str())
            .unwrap_or(title_raw)
            .to_string();
        let mut publisher = lp
            .and_then(|p| p.get("publisher"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if let Some((ep, _, clean)) = extract_publisher_from_title(title_raw) {
            if publisher.is_empty() {
                publisher = ep;
            }
            if !clean.is_empty() {
                book_title = clean;
            }
        }
        let isbn = lp
            .and_then(|p| p.get("isbn"))
            .and_then(|v| v.as_str())
            .map(String::from)
            .or_else(|| extract_isbn(raw_text))
            .unwrap_or_default();
        let authors: Vec<String> = lp
            .and_then(|p| p.get("authors"))
            .or_else(|| parsed.get("authors"))
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
            .unwrap_or_default();
        let first_author = first_author_surname(&authors);
        let year = lp
            .and_then(|p| p.get("year"))
            .or_else(|| parsed.get("year"))
            .and_then(|v| v.as_i64());

        let queries = build_queries(&book_title, title_raw, &publisher, &isbn, &first_author);
        let mut query_used = String::new();
        let mut query_type = "none";
        let mut total_found = 0u64;
        let mut scored: Vec<Value> = Vec::new();

        for (q, qt) in queries {
            let (t, raw_cands) = run_query(&client, &q, api_key, max_results);
            query_used = q;
            query_type = qt;
            total_found = t;
            if !raw_cands.is_empty() {
                let mut cur: Vec<Value> = raw_cands
                    .iter()
                    .filter_map(|c| {
                        score_candidate(c, &book_title, &first_author, year, &publisher, &isbn)
                    })
                    .collect();
                cur.sort_by(|a, b| {
                    let sa = a.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let sb = b.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
                });
                if !cur.is_empty() {
                    scored = cur;
                    break;
                }
            }
        }

        if !scored.is_empty() {
            candidate_count += 1;
        } else {
            no_candidate_count += 1;
        }
        out_items.push(json!({
            "reference_id": rid,
            "query_used": query_used,
            "query_type": query_type,
            "total_results_found": total_found,
            "candidates": scored,
        }));

        if i + 1 < book_refs.len() {
            thread::sleep(Duration::from_millis(REQUEST_DELAY_MS));
        }
    }

    Ok(json!({
        "total_searched": book_refs.len(),
        "candidate_count": candidate_count,
        "no_candidate_count": no_candidate_count,
        "items": out_items,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_book_like_strict() {
        let article_no_doi = json!({
            "reference_id": "R001",
            "raw_text": "Smith J. (2022). Plain article without volume.",
            "parsed": {"title": "Plain article", "doi": null, "volume": null, "issue": null}
        });
        assert!(!is_book_like(&article_no_doi, None));

        let book_with_pub = json!({
            "reference_id": "R002",
            "raw_text": "Kempe (1968). The Battered Child (University of Chicago Press).",
            "parsed": {"title": "The Battered Child (University of Chicago Press)"}
        });
        assert!(is_book_like(&book_with_pub, None));

        // DOI article rejected in rule-based fallback even if publisher keyword appears
        let doi_article = json!({
            "reference_id": "R003",
            "raw_text": "Smith (2020). Study (Oxford Press).",
            "parsed": {"title": "Study (Oxford Press)", "doi": "10.1000/xyz"}
        });
        assert!(!is_book_like(&doi_article, None));

        // LLM signals accepted: flags.likely_book, publication_type, book_title
        let llm_flag = json!({"flags": {"likely_book": true}, "parsed": {"title": "My Book"}});
        assert!(is_book_like(&article_no_doi, Some(&llm_flag)));

        let llm_pubtype = json!({"parsed": {"publication_type": "book_chapter", "title": "Ch 1"}});
        assert!(is_book_like(&article_no_doi, Some(&llm_pubtype)));

        let llm_booktitle = json!({"parsed": {"book_title": "Handbook of X"}});
        assert!(is_book_like(&article_no_doi, Some(&llm_booktitle)));
    }

    #[test]
    fn test_extract_and_score_candidate() {
        let item = json!({
            "id": "gb_123",
            "volumeInfo": {
                "title": "The Battered Child",
                "subtitle": "5th Ed",
                "authors": ["Kempe, C. Henry"],
                "publisher": "University of Chicago Press",
                "publishedDate": "1968",
                "industryIdentifiers": [
                    {"type": "ISBN_10", "identifier": "0226430383"},
                    {"type": "ISBN_13", "identifier": "9780226430386"}
                ],
                "description": "Classic work",
                "pageCount": 268,
                "categories": ["Medical", "Psychology"],
                "language": "en",
                "infoLink": "https://books.google.com/example",
                "previewLink": "https://books.google.com/preview"
            }
        });
        let c = extract_volume_candidate(&item);
        assert_eq!(c["google_books_id"], "gb_123");
        assert_eq!(c["publishedDate"], "1968");
        assert_eq!(c["isbn_10"], "0226430383");
        assert_eq!(c["isbn_13"], "9780226430386");
        assert_eq!(c["pageCount"], 268);
        assert_eq!(c["categories"], json!(["Medical", "Psychology"]));
        assert_eq!(c["language"], "en");
        assert_eq!(c["infoLink"], "https://books.google.com/example");
        assert_eq!(c["previewLink"], "https://books.google.com/preview");
        assert_eq!(c["industryIdentifiers"].as_array().unwrap().len(), 2);

        let scored = score_candidate(
            &c,
            "The Battered Child",
            "Kempe",
            Some(1968),
            "University of Chicago Press",
            "9780226430386",
        )
        .unwrap();
        assert_eq!(scored["confidence"], "high");
        assert!(scored["score"].as_f64().unwrap() >= 0.99);
    }
}
