//! Shared normalization, fuzzy comparison, and metadata extraction helpers
//! for literature database verification clients (Crossref, PubMed, CiNii,
//! Semantic Scholar, Google Books).

pub mod cinii;
pub mod crossref;
pub mod google_books;
pub mod manual_search;
pub mod pubmed;
pub mod semantic_scholar;

use std::collections::HashSet;

use regex::Regex;
use serde_json::{json, Value};

/// Decode common HTML entities (handles double-encoding up to 3 passes),
/// strip HTML tags, and replace known encoding corruptions (`€` -> `-`).
pub fn clean_text(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut s = text.replace('€', "-");
    let tag_re = Regex::new(r"<[^>]+>").unwrap();
    for _ in 0..3 {
        let prev = s.clone();
        s = decode_html_entities(&s);
        s = tag_re.replace_all(&s, "").into_owned();
        if s == prev {
            break;
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn decode_html_entities(input: &str) -> String {
    let mut s = input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&ndash;", "–")
        .replace("&mdash;", "—")
        .replace("&nbsp;", " ");
    // Numeric decimal entities &#NNN;
    let dec_re = Regex::new(r"&#(\d+);").unwrap();
    s = dec_re
        .replace_all(&s, |caps: &regex::Captures| {
            caps.get(1)
                .and_then(|m| m.as_str().parse::<u32>().ok())
                .and_then(char::from_u32)
                .map(|c| c.to_string())
                .unwrap_or_else(|| caps[0].to_string())
        })
        .into_owned();
    // Numeric hex entities &#xHHH;
    let hex_re = Regex::new(r"(?i)&#x([0-9a-f]+);").unwrap();
    s = hex_re
        .replace_all(&s, |caps: &regex::Captures| {
            caps.get(1)
                .and_then(|m| u32::from_str_radix(m.as_str(), 16).ok())
                .and_then(char::from_u32)
                .map(|c| c.to_string())
                .unwrap_or_else(|| caps[0].to_string())
        })
        .into_owned();
    s
}

/// Normalize text for comparison: decode HTML, lowercase, strip punctuation,
/// collapse whitespace.
pub fn normalize_for_compare(text: &str) -> String {
    let cleaned = clean_text(text).to_lowercase();
    let filtered: String = cleaned
        .chars()
        .map(|c| if c.is_alphanumeric() || c.is_whitespace() { c } else { ' ' })
        .collect();
    filtered.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn jaccard_similarity(text1: &str, text2: &str) -> f64 {
    let w1: HashSet<&str> = text1.split_whitespace().collect();
    let w2: HashSet<&str> = text2.split_whitespace().collect();
    if w1.is_empty() && w2.is_empty() {
        return 1.0;
    }
    if w1.is_empty() || w2.is_empty() {
        return 0.0;
    }
    let inter = w1.intersection(&w2).count() as f64;
    let union = w1.union(&w2).count() as f64;
    inter / union
}

pub fn compare_title(orig: Option<&str>, cand: Option<&str>) -> &'static str {
    let (Some(o), Some(c)) = (orig.filter(|s| !s.is_empty()), cand.filter(|s| !s.is_empty()))
    else {
        return "unknown";
    };
    let no = normalize_for_compare(o);
    let nc = normalize_for_compare(c);
    if no == nc {
        return "exact";
    }
    if no.contains(&nc) || nc.contains(&no) {
        return "fuzzy";
    }
    if jaccard_similarity(&no, &nc) >= 0.7 {
        return "fuzzy";
    }
    "mismatch"
}

fn extract_surnames(authors: &[String]) -> HashSet<String> {
    let mut set = HashSet::new();
    for author in authors {
        let lower = author.to_lowercase();
        let parts: Vec<&str> = lower.split_whitespace().collect();
        for part in &parts {
            let len = part.chars().count();
            if (len >= 2 && !part.ends_with('.')) || len >= 3 {
                set.insert((*part).to_string());
            }
        }
        if let Some(first) = parts.first() {
            set.insert((*first).to_string());
        }
    }
    set
}

pub fn compare_authors(orig: &[String], cand: &[String]) -> &'static str {
    if orig.is_empty() || cand.is_empty() {
        return "unknown";
    }
    let os = extract_surnames(orig);
    let cs = extract_surnames(cand);
    if os.is_empty() || cs.is_empty() {
        return "unknown";
    }
    let matched = os.iter().filter(|s| cs.contains(*s)).count();
    if matched == os.len() && matched == cs.len() {
        "exact"
    } else if matched > 0 {
        "partial"
    } else {
        "mismatch"
    }
}

pub fn compare_year(orig: Option<i64>, cand: Option<i64>) -> Option<bool> {
    match (orig, cand) {
        (Some(o), Some(c)) => Some(o == c),
        _ => None,
    }
}

pub fn value_authors(v: Option<&Value>) -> Vec<String> {
    v.and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

pub fn value_year(v: Option<&Value>) -> Option<i64> {
    match v {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

pub fn compare_reference(ref_obj: &Value, cand: &Value, matched_by: &str, db_label: &str) -> Value {
    let parsed = ref_obj.get("parsed").unwrap_or(&Value::Null);
    let orig_title = parsed.get("title").and_then(|v| v.as_str());
    let cand_title = cand.get("title").and_then(|v| v.as_str());
    let orig_journal = parsed.get("journal").and_then(|v| v.as_str());
    let cand_journal = cand.get("journal").and_then(|v| v.as_str());
    let orig_authors = value_authors(parsed.get("authors"));
    let cand_authors = value_authors(cand.get("authors"));
    let orig_year = value_year(parsed.get("year"));
    let cand_year = value_year(cand.get("year"));

    let title_match = compare_title(orig_title, cand_title);
    let authors_match = compare_authors(&orig_authors, &cand_authors);
    let year_match = compare_year(orig_year, cand_year);
    let journal_match = compare_title(orig_journal, cand_journal);

    let mut metadata_errors = Vec::new();
    if title_match == "mismatch" {
        metadata_errors.push(format!(
            "Title mismatch: original='{}', {}='{}'",
            clean_text(orig_title.unwrap_or("")),
            db_label,
            clean_text(cand_title.unwrap_or(""))
        ));
    }
    if authors_match == "mismatch" {
        metadata_errors.push("Authors mismatch".to_string());
    }
    if year_match == Some(false) {
        metadata_errors.push(format!(
            "Year mismatch: original={:?}, {}={:?}",
            orig_year, db_label, cand_year
        ));
    }
    if journal_match == "mismatch" {
        metadata_errors.push(format!(
            "Journal mismatch: original='{}', {}='{}'",
            clean_text(orig_journal.unwrap_or("")),
            db_label,
            clean_text(cand_journal.unwrap_or(""))
        ));
    }

    json!({
        "exists": true,
        "matched_by": matched_by,
        "title_match": title_match,
        "authors_match": authors_match,
        "year_match": match year_match { Some(b) => json!(b), None => json!("unknown") },
        "journal_match": journal_match,
        "metadata_errors": metadata_errors,
    })
}

pub fn unmatched_comparison(method: &str, msg: &str) -> Value {
    json!({
        "exists": false,
        "matched_by": method,
        "title_match": "unknown",
        "authors_match": "unknown",
        "year_match": "unknown",
        "journal_match": "unknown",
        "metadata_errors": [msg],
    })
}

pub fn error_result(ref_id: &str, ref_obj: &Value, db_source: &str, method: &str, msg: &str) -> Value {
    json!({
        "reference_id": ref_id,
        "status": "error",
        "method": method,
        "db_source": db_source,
        "original": ref_obj,
        "crossref_result": Value::Null,
        "comparison": {
            "exists": "unknown",
            "matched_by": method,
            "title_match": "unknown",
            "authors_match": "unknown",
            "year_match": "unknown",
            "journal_match": "unknown",
            "metadata_errors": [msg],
        },
        "error": msg,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clean_text_and_compare_title() {
        assert_eq!(clean_text("A &amp;ndash; B <i>C</i> €1"), "A – B C -1");
        assert_eq!(compare_title(Some("Hello World"), Some("hello world!")), "exact");
        assert_eq!(
            compare_title(
                Some("Effects of therapy in children"),
                Some("Effects of therapy in children with trauma")
            ),
            "fuzzy"
        );
        assert_eq!(compare_title(Some("Quantum physics"), Some("Cooking pasta")), "mismatch");
    }

    #[test]
    fn test_compare_authors_and_year() {
        let a = vec!["Smith J.".to_string(), "Doe A.".to_string()];
        let b = vec!["Smith John".to_string(), "Doe Alice".to_string()];
        assert_eq!(compare_authors(&a, &b), "partial");
        assert_eq!(compare_year(Some(2022), Some(2022)), Some(true));
        assert_eq!(compare_year(Some(2022), Some(2023)), Some(false));
        assert_eq!(compare_year(None, Some(2023)), None);
    }
}
