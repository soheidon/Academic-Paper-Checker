//! Citation report & viewer data commands.
//!
//! Commands:
//! - `citation-db-unmatched-report` (from `citations/unmatched_report.py`)
//! - `citation-viewer-data` (from `citations/viewer_data.py`)

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::Path;

use chrono::{FixedOffset, Utc};
use regex::Regex;
use serde_json::{json, Value};

use crate::emit;
use crate::llm_prompts::truncate_chars;

fn jst_now_iso() -> String {
    let jst = FixedOffset::east_opt(9 * 3600).expect("valid JST offset");
    Utc::now().with_timezone(&jst).to_rfc3339()
}

fn read_json_required(path: &Path, code: &str, msg: &str) -> Value {
    if !path.is_file() {
        emit::fail(code, msg);
    }
    let text = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read {}: {}", path.display(), e)),
    };
    match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to parse {}: {}", path.display(), e)),
    }
}

fn read_json_opt_warn(path: &Path, task: &str) -> Option<Value> {
    if !path.is_file() {
        return None;
    }
    let raw = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            emit_warning(task, path.file_name().and_then(|s| s.to_str()).unwrap_or(""), "", &format!("Could not read file ({}); treating as missing.", e));
            return None;
        }
    };
    if raw.trim().is_empty() {
        emit_warning(task, path.file_name().and_then(|s| s.to_str()).unwrap_or(""), "", "File is empty; treating as missing.");
        return None;
    }
    match serde_json::from_str::<Value>(&raw) {
        Ok(v @ Value::Object(_)) | Ok(v @ Value::Array(_)) => Some(v),
        Ok(_) => {
            emit_warning(task, path.file_name().and_then(|s| s.to_str()).unwrap_or(""), "", "Unexpected JSON type; treating as missing.");
            None
        }
        Err(e) => {
            emit_warning(task, path.file_name().and_then(|s| s.to_str()).unwrap_or(""), "", &format!("Invalid JSON ({}); treating as missing.", e));
            None
        }
    }
}

fn emit_warning(task: &str, file_name: &str, reference_id: &str, message: &str) {
    println!(
        "{}",
        json!({
            "event": "warning",
            "task": task,
            "file": file_name,
            "reference_id": reference_id,
            "message": message,
        })
    );
}

fn append_log(log_path: &Path, line: &str) {
    if let Some(parent) = log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(log_path) {
        let _ = f.write_all(line.as_bytes());
    }
}

fn touch_project(proj_path: &Path) {
    if let Ok(text) = fs::read_to_string(proj_path) {
        if let Ok(mut proj) = serde_json::from_str::<Value>(&text) {
            if let Some(obj) = proj.as_object_mut() {
                obj.insert("updated_at".to_string(), json!(jst_now_iso()));
            }
            let _ = fs::write(proj_path, serde_json::to_string_pretty(&proj).unwrap_or_default());
        }
    }
}

fn decode_html_basic(s: &str) -> String {
    let mut out = s.replace('€', "-");
    for _ in 0..3 {
        let prev = out.clone();
        out = out
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&apos;", "'")
            .replace("&nbsp;", " ")
            .replace("&ndash;", "\u{2013}")
            .replace("&mdash;", "\u{2014}");
        if out == prev {
            break;
        }
    }
    out
}

fn clean_text(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let decoded = decode_html_basic(text);
    let tag_re = Regex::new(r"<[^>]+>").unwrap();
    let stripped = tag_re.replace_all(&decoded, "");
    stripped.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn word_overlap(t1: &str, t2: &str) -> f64 {
    if t1.is_empty() && t2.is_empty() {
        return 1.0;
    }
    if t1.is_empty() || t2.is_empty() {
        return 0.0;
    }
    let trim_chars: &[char] = &['.', ',', ';', ':', '(', ')', '[', ']', '"', '\'', '!', '?'];
    let w1: HashSet<String> = clean_text(t1)
        .to_lowercase()
        .split_whitespace()
        .map(|w| w.trim_matches(trim_chars).to_string())
        .collect();
    let w2: HashSet<String> = clean_text(t2)
        .to_lowercase()
        .split_whitespace()
        .map(|w| w.trim_matches(trim_chars).to_string())
        .collect();
    if w1.is_empty() || w2.is_empty() {
        return 0.0;
    }
    let (shorter, longer) = if w1.len() <= w2.len() { (&w1, &w2) } else { (&w2, &w1) };
    let overlap = shorter.iter().filter(|w| longer.contains(*w)).count();
    overlap as f64 / shorter.len() as f64
}

fn classify_mismatch(original: &str, candidate: &str) -> &'static str {
    if original.is_empty() && candidate.is_empty() {
        return "none";
    }
    if original.is_empty() || candidate.is_empty() {
        return "substantive";
    }
    let orig = clean_text(original);
    let cand = clean_text(candidate);
    if orig == cand {
        return "none";
    }
    if orig.to_lowercase() == cand.to_lowercase() {
        return "formatting";
    }
    let dash_re = Regex::new(r"[–—―]").unwrap();
    let od = dash_re.replace_all(&orig.to_lowercase(), "-").to_string();
    let cd = dash_re.replace_all(&cand.to_lowercase(), "-").to_string();
    if od == cd {
        return "formatting";
    }
    let punct_re = Regex::new(r"[^\w\s]").unwrap();
    let oc = punct_re.replace_all(&od, " ").split_whitespace().collect::<Vec<_>>().join(" ");
    let cc = punct_re.replace_all(&cd, " ").split_whitespace().collect::<Vec<_>>().join(" ");
    if oc == cc {
        return "formatting";
    }
    "substantive"
}

const BOOK_KEYWORDS: &[&str] = &[
    "press", "publisher", "publishing", "ed.", "eds.", "edited by",
    "university", "institute", "college", "isbn",
    "book", "handbook", "monograph", "vol.", "pp.",
    "encyclopedia", "compendium",
];
const REPORT_KEYWORDS: &[&str] = &[
    "report", "government", "ministry", "survey", "statistics",
    "white paper", "working paper", "technical report", "bulletin",
    "census", "annual report", "national",
    "oecd", "who ", "unicef", "unesco", "world bank",
    "committee", "commission", "department of",
    "prevention", "conference", "proceedings",
];

fn recommended_action(reason: &str) -> &'static str {
    match reason {
        "no_doi" => "Try OpenAlex or Semantic Scholar (broader coverage, books/chapters). If still unmatched, the reference may need manual look-up.",
        "book_or_chapter" => "Books and chapters are rarely indexed in PubMed. Try OpenAlex (has book coverage) or manual Google Scholar search.",
        "report_or_government_document" => "Government reports and statistical bulletins are often in gray literature. Check the URL if present, or search the agency website directly.",
        "journal_article_without_doi" => "Journal article detected but no DOI in reference. Try title + author + year on Google Scholar or OpenAlex.",
        "title_parse_failure" => "Reference parsing failed to extract a usable title. Review raw reference text and consider manual correction.",
        "author_parse_failure" => "Author extraction may be incomplete. Review raw reference text for unusual formatting.",
        "year_parse_failure" => "Year extraction failed. Check raw reference for date information.",
        "possible_reference_error" => "Reference may contain errors (wrong DOI, misspelled title/author). Cross-check with the original source if possible.",
        "db_coverage_likely_missing" => "Has DOI but not found in Crossref or PubMed. The work may not be indexed in these databases. Try OpenAlex.",
        _ => "Manual verification recommended.",
    }
}

fn classify_reference(ref_item: &Value, cr_item: Option<&Value>) -> (String, Vec<String>, String) {
    let parsed = ref_item.get("parsed").unwrap_or(&Value::Null);
    let raw = ref_item.get("raw_text").and_then(|v| v.as_str()).unwrap_or("");
    let title = parsed.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let doi = parsed.get("doi").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    let authors = parsed.get("authors").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let year = parsed.get("year");

    let text_lower = format!("{} {}", raw, title).to_lowercase();
    let mut reasons = Vec::new();
    if BOOK_KEYWORDS.iter().any(|k| text_lower.contains(k)) {
        reasons.push("book_or_chapter".to_string());
    }
    if REPORT_KEYWORDS.iter().any(|k| text_lower.contains(k)) {
        reasons.push("report_or_government_document".to_string());
    }
    if title.trim().chars().count() < 10 {
        reasons.push("title_parse_failure".to_string());
    }
    if authors.is_empty() || authors.iter().all(|a| a.as_str().unwrap_or("").trim().chars().count() < 2) {
        reasons.push("author_parse_failure".to_string());
    }
    let missing_year = match year {
        None | Some(Value::Null) => true,
        Some(Value::Number(n)) => n.as_i64() == Some(0),
        Some(Value::String(s)) => s.trim().is_empty(),
        _ => false,
    };
    if missing_year {
        reasons.push("year_parse_failure".to_string());
    }
    if doi.is_none()
        && !reasons.iter().any(|r| r == "book_or_chapter" || r == "report_or_government_document")
    {
        reasons.push("no_doi".to_string());
    }
    if doi.is_some() && !reasons.iter().any(|r| r == "book_or_chapter") {
        reasons.push("db_coverage_likely_missing".to_string());
    }
    if let (Some(cr), Some(_)) = (cr_item, doi) {
        let has_404 = cr
            .get("comparison")
            .and_then(|c| c.get("metadata_errors"))
            .and_then(|e| e.as_array())
            .is_some_and(|arr| {
                arr.iter().any(|x| {
                    let s = x.as_str().unwrap_or("").to_lowercase();
                    s.contains("not found") || s.contains("400")
                })
            });
        if has_404 {
            reasons.push("possible_reference_error".to_string());
        }
    }
    let journal_re = Regex::new(r"\b\d+\s*\(\d+\)\s*[,:]\s*\d+").unwrap();
    if journal_re.is_match(raw)
        && doi.is_none()
        && !reasons.iter().any(|r| r == "book_or_chapter" || r == "report_or_government_document")
    {
        reasons.push("journal_article_without_doi".to_string());
    }
    if reasons.is_empty() {
        reasons.push(if doi.is_some() {
            "db_coverage_likely_missing".to_string()
        } else {
            "possible_reference_error".to_string()
        });
    }
    let primary = reasons[0].clone();
    let rec = recommended_action(&primary).to_string();
    (primary, reasons, rec)
}

fn find_suspicious_matches(pm_results: Option<&Value>, cr_results: Option<&Value>) -> Vec<Value> {
    let mut suspicious = Vec::new();
    let check = |items: &[Value], db_source: &str, out: &mut Vec<Value>| {
        for item in items {
            if item.get("status").and_then(|v| v.as_str()) != Some("matched") {
                continue;
            }
            let comp = item.get("comparison").unwrap_or(&Value::Null);
            let method = item.get("method").and_then(|v| v.as_str()).unwrap_or("");
            let rid = item.get("reference_id").and_then(|v| v.as_str()).unwrap_or("");
            let orig_parsed = item.get("original").and_then(|o| o.get("parsed")).unwrap_or(&Value::Null);
            let matched = item
                .get("pubmed_result")
                .or_else(|| item.get("crossref_result"))
                .unwrap_or(&Value::Null);

            let mut title_fmt_only = false;
            if comp.get("title_match").and_then(|v| v.as_str()) == Some("mismatch") {
                let ot = clean_text(orig_parsed.get("title").and_then(|v| v.as_str()).unwrap_or(""));
                let dt = clean_text(matched.get("title").and_then(|v| v.as_str()).unwrap_or(""));
                let otl = ot.to_lowercase();
                let dtl = dt.to_lowercase();
                if otl == dtl {
                    title_fmt_only = true;
                } else if !dtl.is_empty() && !otl.is_empty() && (otl.contains(&dtl) || dtl.contains(&otl)) {
                    title_fmt_only = true;
                } else if method == "doi"
                    && comp.get("year_match").and_then(|v| v.as_bool()) == Some(true)
                    && matches!(comp.get("authors_match").and_then(|v| v.as_str()), Some("exact" | "partial"))
                    && word_overlap(&ot, &dt) >= 0.70
                {
                    title_fmt_only = true;
                }
            }

            let mut journal_fmt_only = false;
            if comp.get("journal_match").and_then(|v| v.as_str()) == Some("mismatch") {
                let oj = clean_text(orig_parsed.get("journal").and_then(|v| v.as_str()).unwrap_or(""));
                let dj = clean_text(matched.get("journal").and_then(|v| v.as_str()).unwrap_or(""));
                if oj.to_lowercase() == dj.to_lowercase() {
                    journal_fmt_only = true;
                }
            }

            let mut reasons = Vec::new();
            let authors_mm = comp.get("authors_match").and_then(|v| v.as_str()) == Some("mismatch");
            let year_mm = comp.get("year_match").and_then(|v| v.as_bool()) == Some(false);
            let title_mm = comp.get("title_match").and_then(|v| v.as_str()) == Some("mismatch");
            let journal_mm = comp.get("journal_match").and_then(|v| v.as_str()) == Some("mismatch");

            if method == "title" && authors_mm {
                reasons.push("title_only_with_author_mismatch".to_string());
            }
            if method == "title" && year_mm {
                reasons.push("title_only_with_year_mismatch".to_string());
            }
            if method == "doi" && title_mm && !title_fmt_only {
                reasons.push("doi_match_but_title_mismatch".to_string());
            }
            let mm_count = [
                title_mm && !title_fmt_only,
                authors_mm,
                year_mm,
                journal_mm && !journal_fmt_only,
            ]
            .into_iter()
            .filter(|b| *b)
            .count();
            if mm_count >= 2 {
                reasons.push(format!("multiple_mismatches({})", mm_count));
            }
            if mm_count >= 1 && method == "title" {
                reasons.push("weak_title_only_match".to_string());
            }

            if !reasons.is_empty() {
                out.push(json!({
                    "reference_id": rid,
                    "db_source": db_source,
                    "method": method,
                    "comparison": comp,
                    "suspicious_reasons": reasons,
                    "original": item.get("original").cloned().unwrap_or_else(|| json!({})),
                    "matched_record": matched,
                }));
            }
        }
    };
    if let Some(items) = pm_results.and_then(|v| v.get("items").and_then(|a| a.as_array())) {
        check(items, "PubMed", &mut suspicious);
    }
    if let Some(items) = cr_results.and_then(|v| v.get("items").and_then(|a| a.as_array())) {
        check(items, "Crossref", &mut suspicious);
    }
    suspicious
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn build_item_map(data: Option<&Value>) -> HashMap<String, Value> {
    let mut m = HashMap::new();
    if let Some(items) = data.and_then(|d| d.get("items").and_then(|v| v.as_array())) {
        for it in items {
            if let Some(rid) = it.get("reference_id").and_then(|v| v.as_str()) {
                m.insert(rid.to_string(), it.clone());
            }
        }
    }
    m
}

fn pct(part: usize, whole: usize) -> String {
    if whole == 0 {
        "0%".to_string()
    } else {
        format!("{}%", ((part as f64 / whole as f64) * 100.0).round() as usize)
    }
}

fn reason_title(r: &str) -> String {
    r.replace('_', " ")
        .split_whitespace()
        .map(|w| {
            let mut ch = w.chars();
            match ch.next() {
                Some(f) => format!("{}{}", f.to_uppercase(), ch.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn cmd_citation_db_unmatched_report(project_dir: &str) {
    let task_id = "unmatched-report";
    let proj_root = Path::new(project_dir);
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0}));
    let proj_path = proj_root.join("project.json");
    if !proj_path.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }
    let citations_dir = proj_root.join("citations");
    let refs = read_json_required(
        &citations_dir.join("references_split.json"),
        "NO_REFERENCES_SPLIT",
        "citations/references_split.json not found. Run extract-citations first.",
    );

    println!("{}", json!({"event": "progress", "task": task_id, "step": "classify", "percent": 30}));
    let cr_results = read_json_opt_warn(&citations_dir.join("db_crossref_results.json"), task_id);
    let pm_results = read_json_opt_warn(&citations_dir.join("db_pubmed_results.json"), task_id);
    let cr_map = build_item_map(cr_results.as_ref());
    let pm_map = build_item_map(pm_results.as_ref());

    let items = refs.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let total = refs.get("total_references").and_then(|v| v.as_u64()).unwrap_or(items.len() as u64) as usize;

    let mut unmatched = Vec::new();
    for r in &items {
        let rid = r.get("reference_id").and_then(|v| v.as_str()).unwrap_or("");
        let cr_item = cr_map.get(rid);
        let pm_item = pm_map.get(rid);
        let cr_status = cr_item.and_then(|x| x.get("status")).and_then(|v| v.as_str()).unwrap_or("unknown");
        let pm_status = pm_item.and_then(|x| x.get("status")).and_then(|v| v.as_str()).unwrap_or("unknown");
        if cr_status != "matched" && pm_status != "matched" {
            let (primary, all_reasons, rec) = classify_reference(r, cr_item);
            let parsed = r.get("parsed").unwrap_or(&Value::Null);
            unmatched.push(json!({
                "reference_id": rid,
                "raw_reference_text": r.get("raw_text").and_then(|v| v.as_str()).unwrap_or(""),
                "parsed_title": parsed.get("title").cloned().unwrap_or(Value::Null),
                "parsed_authors": parsed.get("authors").cloned().unwrap_or_else(|| json!([])),
                "parsed_year": parsed.get("year").cloned().unwrap_or(Value::Null),
                "parsed_doi": parsed.get("doi").cloned().unwrap_or(Value::Null),
                "crossref_status": cr_status,
                "pubmed_status": pm_status,
                "suspected_reason": primary,
                "all_reasons": all_reasons,
                "recommended_action": rec,
            }));
        }
    }

    let suspicious = find_suspicious_matches(pm_results.as_ref(), cr_results.as_ref());
    let suspicious_ids: HashSet<String> = suspicious
        .iter()
        .filter_map(|s| s.get("reference_id").and_then(|v| v.as_str()).map(str::to_string))
        .collect();

    let cr_matched_ids: HashSet<String> = cr_map
        .iter()
        .filter(|(_, v)| v.get("status").and_then(|x| x.as_str()) == Some("matched"))
        .map(|(k, _)| k.clone())
        .collect();
    let pm_matched_ids: HashSet<String> = pm_map
        .iter()
        .filter(|(_, v)| v.get("status").and_then(|x| x.as_str()) == Some("matched"))
        .map(|(k, _)| k.clone())
        .collect();

    let verified_both: HashSet<String> = cr_matched_ids
        .intersection(&pm_matched_ids)
        .filter(|id| !suspicious_ids.contains(*id))
        .cloned()
        .collect();
    let verified_cr_only: HashSet<String> = cr_matched_ids
        .difference(&pm_matched_ids)
        .filter(|id| !suspicious_ids.contains(*id))
        .cloned()
        .collect();
    let verified_pm_only: HashSet<String> = pm_matched_ids
        .difference(&cr_matched_ids)
        .filter(|id| !suspicious_ids.contains(*id))
        .cloned()
        .collect();
    let total_verified = verified_both.len() + verified_cr_only.len() + verified_pm_only.len();

    println!("{}", json!({"event": "progress", "task": task_id, "step": "save", "percent": 80}));

    // Write unmatched review MD
    let mut reason_counts: BTreeMap<String, usize> = BTreeMap::new();
    for u in &unmatched {
        let r = u.get("suspected_reason").and_then(|v| v.as_str()).unwrap_or("unknown").to_string();
        *reason_counts.entry(r).or_insert(0) += 1;
    }
    let mut md_lines = vec![
        "# Unmatched References Review".to_string(),
        String::new(),
        format!("**Total unmatched**: {}", unmatched.len()),
        String::new(),
        "These references could not be verified against Crossref or PubMed.".to_string(),
        String::new(),
        "## Summary by Suspected Reason".to_string(),
        String::new(),
    ];
    let mut rc_vec: Vec<(String, usize)> = reason_counts.into_iter().collect();
    rc_vec.sort_by(|a, b| b.1.cmp(&a.1));
    for (r, cnt) in &rc_vec {
        md_lines.push(format!("- **{}**: {}", reason_title(r), cnt));
    }
    md_lines.extend([String::new(), "## Detailed List".to_string(), String::new()]);
    for u in &unmatched {
        let rid = u.get("reference_id").and_then(|v| v.as_str()).unwrap_or("");
        let rsn = u.get("suspected_reason").and_then(|v| v.as_str()).unwrap_or("unknown");
        let raw = truncate_chars(u.get("raw_reference_text").and_then(|v| v.as_str()).unwrap_or(""), 200);
        let title = truncate_chars(u.get("parsed_title").and_then(|v| v.as_str()).unwrap_or("?"), 120);
        let authors = u.get("parsed_authors").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let mut a_str = authors.iter().take(3).filter_map(|x| x.as_str()).collect::<Vec<_>>().join("; ");
        if a_str.is_empty() { a_str = "?".to_string(); }
        if authors.len() > 3 { a_str.push_str(" et al."); }
        let y_str = u.get("parsed_year").filter(|v| !v.is_null()).map(|v| v.to_string()).unwrap_or_else(|| "?".to_string());
        let doi_str = u.get("parsed_doi").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).unwrap_or("None");
        let all_r = u.get("all_reasons").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
        md_lines.extend([
            format!("### {} — {}", rid, reason_title(rsn)),
            String::new(),
            format!("**Raw**: {}", raw),
            String::new(),
            format!("**Parsed**: {} ({}). {}", a_str, y_str, title),
            String::new(),
            format!("**DOI**: {}", doi_str),
            format!("**Crossref**: {} | **PubMed**: {}", u["crossref_status"].as_str().unwrap_or("unknown"), u["pubmed_status"].as_str().unwrap_or("unknown")),
            format!("**Suspected Reason**: {}", reason_title(rsn)),
            format!("**All Reasons**: {}", all_r),
            format!("**Recommended Action**: {}", u["recommended_action"].as_str().unwrap_or("")),
            String::new(),
            "---".to_string(),
            String::new(),
        ]);
    }
    let _ = fs::write(citations_dir.join("db_unmatched_references_review.md"), md_lines.join("\n"));

    // Write unmatched CSV
    let mut csv_lines = vec!["reference_id,raw_reference_text,parsed_title,parsed_authors,parsed_year,parsed_doi,crossref_status,pubmed_status,suspected_reason,recommended_action".to_string()];
    for u in &unmatched {
        let authors_j = u.get("parsed_authors").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("; ")).unwrap_or_default();
        let row = [
            u["reference_id"].as_str().unwrap_or(""),
            u["raw_reference_text"].as_str().unwrap_or(""),
            u["parsed_title"].as_str().unwrap_or(""),
            &authors_j,
            &u.get("parsed_year").filter(|v| !v.is_null()).map(|v| v.to_string()).unwrap_or_default(),
            u["parsed_doi"].as_str().unwrap_or(""),
            u["crossref_status"].as_str().unwrap_or(""),
            u["pubmed_status"].as_str().unwrap_or(""),
            u["suspected_reason"].as_str().unwrap_or(""),
            u["recommended_action"].as_str().unwrap_or(""),
        ]
        .iter()
        .map(|s| csv_escape(s))
        .collect::<Vec<_>>()
        .join(",");
        csv_lines.push(row);
    }
    let _ = fs::write(citations_dir.join("db_unmatched_references_review.csv"), csv_lines.join("\n"));

    // Write suspicious matches MD
    let mut susp_md = vec![
        "# Suspicious Matches Review".to_string(),
        String::new(),
        format!("**Total suspicious matches**: {}", suspicious.len()),
        String::new(),
        "These references were matched by Crossref or PubMed but the match quality is questionable.".to_string(),
        String::new(),
        "---".to_string(),
        String::new(),
    ];
    if suspicious.is_empty() {
        susp_md.push("No suspicious matches found.".to_string());
    } else {
        for s in &suspicious {
            let sr = s.get("suspicious_reasons").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
            susp_md.extend([
                format!("## {} — {} ({})", s["reference_id"].as_str().unwrap_or(""), s["db_source"].as_str().unwrap_or(""), s["method"].as_str().unwrap_or("")),
                String::new(),
                format!("**Suspicious reasons**: {}", sr),
                String::new(),
                "---".to_string(),
                String::new(),
            ]);
        }
    }
    let _ = fs::write(citations_dir.join("db_suspicious_matches_review.md"), susp_md.join("\n"));

    // Write summary MD
    let cr_matched = cr_results.as_ref().and_then(|v| v.get("matched_count")).and_then(|v| v.as_u64()).unwrap_or(cr_matched_ids.len() as u64) as usize;
    let pm_matched = pm_results.as_ref().and_then(|v| v.get("matched_count")).and_then(|v| v.as_u64()).unwrap_or(pm_matched_ids.len() as u64) as usize;
    let sum_md = [
        "# Citation Verification Summary".to_string(),
        String::new(),
        "| Category | Count | % |".to_string(),
        "|----------|-------|---|".to_string(),
        format!("| Total references | {} | 100% |", total),
        format!("| Verified (both DBs) | {} | {} |", verified_both.len(), pct(verified_both.len(), total)),
        format!("| Verified (Crossref only) | {} | {} |", verified_cr_only.len(), pct(verified_cr_only.len(), total)),
        format!("| Verified (PubMed only) | {} | {} |", verified_pm_only.len(), pct(verified_pm_only.len(), total)),
        format!("| **Total verified** | **{}** | **{}** |", total_verified, pct(total_verified, total)),
        format!("| Suspicious matches | {} | {} |", suspicious.len(), pct(suspicious.len(), total)),
        format!("| Unmatched | {} | {} |", unmatched.len(), pct(unmatched.len(), total)),
        String::new(),
        format!("Crossref matched: {} | PubMed matched: {}", cr_matched, pm_matched),
        String::new(),
    ]
    .join("\n");
    let _ = fs::write(citations_dir.join("db_verification_summary.md"), sum_md);

    // Clean suspicious from db_verified_references.json
    let verified_path = citations_dir.join("db_verified_references.json");
    if verified_path.is_file() {
        if let Ok(text) = fs::read_to_string(&verified_path) {
            if let Ok(mut data) = serde_json::from_str::<Value>(&text) {
                if let Some(obj) = data.as_object_mut() {
                    let orig_items = obj.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
                    let orig_len = orig_items.len();
                    let cleaned: Vec<Value> = orig_items
                        .into_iter()
                        .filter(|it| {
                            let rid = it.get("reference_id").and_then(|v| v.as_str()).unwrap_or("");
                            !suspicious_ids.contains(rid)
                        })
                        .collect();
                    let removed = orig_len.saturating_sub(cleaned.len());
                    obj.insert("items".to_string(), Value::Array(cleaned));
                    if removed > 0 {
                        let s_list: Vec<Value> = suspicious_ids.iter().map(|s| json!(s)).collect();
                        obj.insert("suspicious_removed".to_string(), Value::Array(s_list));
                        obj.insert("suspicious_removed_count".to_string(), json!(removed));
                    }
                }
                let _ = fs::write(&verified_path, serde_json::to_string_pretty(&data).unwrap_or_default());
            }
        }
    }

    let now = jst_now_iso();
    append_log(
        &proj_root.join("logs").join("citation_db.log"),
        &format!(
            "[{}] citation-db-unmatched-report: verified={}, suspicious={}, unmatched={}\n",
            now, total_verified, suspicious.len(), unmatched.len()
        ),
    );
    touch_project(&proj_path);

    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "total_verified": total_verified,
            "suspicious": suspicious.len(),
            "unmatched": unmatched.len(),
            "total": total,
            "message": format!("Unmatched report complete: {} verified, {} suspicious, {} unmatched.", total_verified, suspicious.len(), unmatched.len()),
        })
    );
}

// ═════════════════════════════════════════════════════════════════════════════
// citation-viewer-data
// ═════════════════════════════════════════════════════════════════════════════

fn comp_quality(v: &Value) -> i32 {
    match v {
        Value::String(s) if s == "exact" => 3,
        Value::Bool(true) => 3,
        Value::String(s) if s == "fuzzy" || s == "partial" => 2,
        Value::String(s) if s == "mismatch" => 1,
        Value::Bool(false) => 1,
        _ => 0,
    }
}

fn pick_comparison_field(
    cr: Option<&Value>,
    pm: Option<&Value>,
    s2: Option<&Value>,
    cn: Option<&Value>,
    field: &str,
) -> Value {
    let mut best = Value::Null;
    let mut best_q = -1;
    for item in [cr, pm, s2, cn].into_iter().flatten() {
        let v = item.get("comparison").and_then(|c| c.get(field)).unwrap_or(&Value::Null);
        let q = comp_quality(v);
        if q > best_q {
            best_q = q;
            best = v.clone();
        }
    }
    best
}

fn build_warnings(ref_item: &Value, cr_item: Option<&Value>, pm_item: Option<&Value>) -> Vec<String> {
    let mut warnings = Vec::new();
    let parsed = ref_item.get("parsed").unwrap_or(&Value::Null);
    let doi = parsed.get("doi").and_then(|v| v.as_str()).unwrap_or("");

    if let Some(cr) = cr_item {
        let comp = cr.get("comparison").unwrap_or(&Value::Null);
        let cr_method = cr.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let cr_result = cr.get("crossref_result").unwrap_or(&Value::Null);

        if cr_method == "doi" && comp.get("title_match").and_then(|v| v.as_str()) == Some("mismatch") {
            let cr_doi = cr_result.get("doi").and_then(|v| v.as_str()).unwrap_or("");
            if !doi.is_empty() && !cr_doi.is_empty() && doi != cr_doi {
                warnings.push(format!("DOIが途中で切れている可能性がある (原稿: {}, DB: {})", doi, cr_doi));
            }
        }
        if matches!(cr_method, "title" | "title_search") {
            warnings.push("タイトルのみの一致（DOI未照合）".to_string());
        }
        if comp.get("authors_match").and_then(|v| v.as_str()) == Some("mismatch") {
            let cr_authors = clean_text(
                &cr_result
                    .get("authors")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("; "))
                    .unwrap_or_default(),
            );
            let ms_authors = clean_text(
                &parsed
                    .get("authors")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("; "))
                    .unwrap_or_default(),
            );
            if cr_authors.to_lowercase() == ms_authors.to_lowercase() {
                warnings.push("著者: 表記ゆれのみ（内容は一致）".to_string());
            } else {
                warnings.push("著者が一致しない".to_string());
            }
        }
        if comp.get("year_match").and_then(|v| v.as_bool()) == Some(false) {
            warnings.push("出版年が一致しない".to_string());
        }
        if comp.get("journal_match").and_then(|v| v.as_str()) == Some("mismatch") {
            let cr_j = clean_text(cr_result.get("journal").and_then(|v| v.as_str()).unwrap_or(""));
            let ms_j = clean_text(parsed.get("journal").and_then(|v| v.as_str()).unwrap_or(""));
            if cr_j.to_lowercase() == ms_j.to_lowercase() {
                warnings.push("雑誌名: 表記ゆれのみ（内容は一致）".to_string());
            } else {
                warnings.push("雑誌名が一致しない".to_string());
            }
        }
    }

    if let Some(pm) = pm_item {
        let comp = pm.get("comparison").unwrap_or(&Value::Null);
        let pm_method = pm.get("method").and_then(|v| v.as_str()).unwrap_or("");
        if pm_method == "title"
            && comp.get("title_match").and_then(|v| v.as_str()) != Some("exact")
            && !warnings.iter().any(|w| w == "タイトルのみの一致（DOI未照合）")
        {
            warnings.push("タイトルのみの一致（DOI未照合）".to_string());
        }
    }

    if ref_item.get("parse_confidence").and_then(|v| v.as_str()) == Some("low") {
        warnings.push("文献情報の解析精度が低い".to_string());
    }

    let mut seen = HashSet::new();
    warnings.into_iter().filter(|w| seen.insert(w.clone())).collect()
}

fn build_mismatches(cr_item: Option<&Value>, pm_item: Option<&Value>) -> Vec<String> {
    let mut mismatches = Vec::new();
    for item in [cr_item, pm_item].into_iter().flatten() {
        if let Some(errs) = item
            .get("comparison")
            .and_then(|c| c.get("metadata_errors"))
            .and_then(|e| e.as_array())
        {
            for e in errs {
                if let Some(s) = e.as_str() {
                    if !mismatches.iter().any(|x| x == s) {
                        mismatches.push(s.to_string());
                    }
                }
            }
        }
    }
    mismatches
}

fn load_map_by_key(data: Option<&Value>, array_key: &str) -> HashMap<String, Value> {
    let mut m = HashMap::new();
    if let Some(arr) = data.and_then(|d| d.get(array_key)).and_then(|v| v.as_array()) {
        for it in arr {
            if let Some(rid) = it.get("reference_id").and_then(|v| v.as_str()) {
                m.insert(rid.to_string(), it.clone());
            }
        }
    }
    m
}

pub fn cmd_citation_viewer_data(project_dir: &str) {
    let task_id = "viewer-data";
    let proj_root = Path::new(project_dir);
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0}));
    let proj_path = proj_root.join("project.json");
    if !proj_path.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }
    let citations_dir = proj_root.join("citations");
    let refs = read_json_required(
        &citations_dir.join("references_split.json"),
        "NO_REFERENCES_SPLIT",
        "citations/references_split.json not found. Run extract-citations first.",
    );

    println!("{}", json!({"event": "progress", "task": task_id, "step": "assemble", "percent": 30}));
    let cr_res = read_json_opt_warn(&citations_dir.join("db_crossref_results.json"), task_id);
    let pm_res = read_json_opt_warn(&citations_dir.join("db_pubmed_results.json"), task_id);
    let vr_res = read_json_opt_warn(&citations_dir.join("db_verified_references.json"), task_id);
    let cn_res = read_json_opt_warn(&citations_dir.join("db_cinii_results.json"), task_id);
    let s2_res = read_json_opt_warn(&citations_dir.join("db_semantic_scholar_results.json"), task_id);
    let llm_rep_res = read_json_opt_warn(&citations_dir.join("references_repaired_llm.json"), task_id);
    let gb_res = read_json_opt_warn(&citations_dir.join("db_google_books_candidates.json"), task_id);
    let hv_res = read_json_opt_warn(&citations_dir.join("human_verified_references.json"), task_id);
    let ss_res = read_json_opt_warn(&citations_dir.join("llm_search_suggestions.json"), task_id);
    let def_res = read_json_opt_warn(&citations_dir.join("deferred_references.json"), task_id);
    let flg_res = read_json_opt_warn(&citations_dir.join("reference_llm_flags.json"), task_id);
    let jr_res = read_json_opt_warn(&citations_dir.join("journal_resolve_llm.json"), task_id);
    let sr_res = read_json_opt_warn(&citations_dir.join("references_searched_llm.json"), task_id);

    let cr_map = build_item_map(cr_res.as_ref());
    let pm_map = build_item_map(pm_res.as_ref());
    let cn_map = build_item_map(cn_res.as_ref());
    let s2_map = build_item_map(s2_res.as_ref());
    let llm_map = build_item_map(llm_rep_res.as_ref());
    let gb_map = build_item_map(gb_res.as_ref());
    let hv_map = build_item_map(hv_res.as_ref());
    let ss_map = build_item_map(ss_res.as_ref());
    let def_map = build_item_map(def_res.as_ref());
    let flg_map = build_item_map(flg_res.as_ref());
    let jr_map = load_map_by_key(jr_res.as_ref(), "references");
    let sr_map = build_item_map(sr_res.as_ref());

    let suspicious = find_suspicious_matches(pm_res.as_ref(), cr_res.as_ref());
    let suspicious_ids: HashSet<String> = suspicious
        .iter()
        .filter_map(|s| s.get("reference_id").and_then(|v| v.as_str()).map(str::to_string))
        .collect();
    let verified_ids: HashSet<String> = vr_res
        .as_ref()
        .and_then(|d| d.get("items"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|it| it.get("reference_id").and_then(|v| v.as_str()))
                .filter(|id| !suspicious_ids.contains(*id))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let mut cards = serde_json::Map::new();
    let mut tab_verified = Vec::new();
    let mut tab_unmatched = Vec::new();
    let mut tab_suspicious = Vec::new();
    let mut tab_repaired = Vec::new();
    let mut tab_crossref = Vec::new();
    let mut tab_pubmed = Vec::new();
    let mut tab_cinii = Vec::new();
    let mut tab_s2 = Vec::new();
    let mut tab_googlebooks = Vec::new();
    let mut tab_deferred = Vec::new();
    let mut tab_later_llm = Vec::new();

    let items = refs.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    for r in &items {
        let rid = r.get("reference_id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let cr = cr_map.get(&rid);
        let pm = pm_map.get(&rid);
        let cn = cn_map.get(&rid);
        let s2 = s2_map.get(&rid);
        let llm = llm_map.get(&rid);
        let gb = gb_map.get(&rid);
        let hv = hv_map.get(&rid);
        let ss = ss_map.get(&rid);
        let def = def_map.get(&rid);
        let flg = flg_map.get(&rid);
        let jr = jr_map.get(&rid);
        let sr = sr_map.get(&rid);

        let is_matched = |x: Option<&Value>| x.and_then(|v| v.get("status")).and_then(|s| s.as_str()) == Some("matched");
        let is_error = |x: Option<&Value>| x.and_then(|v| v.get("status")).and_then(|s| s.as_str()) == Some("error");
        let hv_status = hv.and_then(|v| v.get("status")).and_then(|s| s.as_str());
        let hv_source = hv.and_then(|v| v.get("source")).and_then(|s| s.as_str());
        let sr_ident = sr.and_then(|v| v.get("identified")).and_then(|b| b.as_bool()).unwrap_or(false);
        let sr_conf = sr.and_then(|v| v.get("confidence")).and_then(|s| s.as_str()).unwrap_or("none");

        let status = if hv_status.is_some() || verified_ids.contains(&rid) || (sr_ident && sr_conf == "high") {
            "verified"
        } else if suspicious_ids.contains(&rid) {
            "suspicious"
        } else if is_error(cr) || is_error(pm) || is_error(cn) || is_error(s2) {
            "error"
        } else if is_matched(cr) || is_matched(pm) || is_matched(cn) || is_matched(s2) {
            "verified"
        } else {
            "unmatched"
        };

        let mut src_parts = Vec::new();
        if is_matched(cr) { src_parts.push("Crossref"); tab_crossref.push(rid.clone()); }
        if is_matched(pm) { src_parts.push("PubMed"); tab_pubmed.push(rid.clone()); }
        if is_matched(s2) { src_parts.push("Semantic Scholar"); tab_s2.push(rid.clone()); }
        if is_matched(cn) { src_parts.push("CiNii"); tab_cinii.push(rid.clone()); }
        let best_source_db = if src_parts.is_empty() { Value::Null } else { json!(src_parts.join(" + ")) };

        let parsed = r.get("parsed").unwrap_or(&Value::Null);
        let mut authors: Vec<String> = parsed.get("authors").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).map(clean_text).collect()).unwrap_or_default();
        let mut year = parsed.get("year").cloned().unwrap_or(Value::Null);
        let mut title = clean_text(parsed.get("title").and_then(|v| v.as_str()).unwrap_or(""));
        let mut journal = clean_text(parsed.get("journal").and_then(|v| v.as_str()).unwrap_or(""));
        let mut volume = parsed.get("volume").cloned().unwrap_or(Value::Null);
        let mut issue = parsed.get("issue").cloned().unwrap_or(Value::Null);
        let mut pages = parsed.get("pages").cloned().unwrap_or(Value::Null);
        let mut doi = parsed.get("doi").cloned().unwrap_or(Value::Null);
        let mut parse_confidence = r.get("parse_confidence").and_then(|v| v.as_str()).unwrap_or("low").to_string();
        let mut using_llm_parsed = false;

        if let Some(lp) = llm.and_then(|x| x.get("parsed")) {
            if let Some(arr) = lp.get("authors").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) {
                authors = arr.iter().filter_map(|x| x.as_str()).map(clean_text).collect();
                using_llm_parsed = true;
            }
            if lp.get("year").is_some_and(|v| !v.is_null()) { year = lp["year"].clone(); }
            if let Some(t) = lp.get("title").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                title = clean_text(t);
                using_llm_parsed = true;
            }
            if let Some(j) = lp.get("journal").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) { journal = clean_text(j); }
            if lp.get("volume").is_some_and(|v| !v.is_null()) { volume = lp["volume"].clone(); }
            if lp.get("issue").is_some_and(|v| !v.is_null()) { issue = lp["issue"].clone(); }
            if lp.get("pages").is_some_and(|v| !v.is_null()) { pages = lp["pages"].clone(); }
            if lp.get("doi").is_some_and(|v| !v.is_null()) { doi = lp["doi"].clone(); }
            if let Some(c) = llm.and_then(|x| x.get("confidence")).and_then(|v| v.as_str()) { parse_confidence = c.to_string(); }
        }

        let db_candidate = |item: Option<&Value>, key: &str| -> Option<Value> {
            let it = item.filter(|x| is_matched(Some(*x)))?;
            let res = it.get(key)?;
            Some(json!({
                "title": clean_text(res.get("title").and_then(|v| v.as_str()).unwrap_or("")),
                "authors": res.get("authors").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).map(clean_text).collect::<Vec<_>>()).unwrap_or_default(),
                "year": res.get("year").cloned().unwrap_or(Value::Null),
                "journal": clean_text(res.get("journal").and_then(|v| v.as_str()).unwrap_or("")),
                "volume": res.get("volume").cloned().unwrap_or(Value::Null),
                "issue": res.get("issue").cloned().unwrap_or(Value::Null),
                "pages": res.get("pages").cloned().unwrap_or(Value::Null),
                "doi": res.get("doi").cloned().unwrap_or(Value::Null),
                "type": res.get("type").cloned().unwrap_or(Value::Null),
                "source_db": it.get("db_source").cloned().unwrap_or(Value::Null),
            }))
        };
        let mut correct_candidate = db_candidate(cr, "crossref_result")
            .or_else(|| db_candidate(pm, "pubmed_result"))
            .or_else(|| db_candidate(s2, "ss_result"))
            .or_else(|| db_candidate(cn, "cinii_result"));

        if hv_status == Some("human_verified") {
            let src = hv_source.unwrap_or("");
            let accepted = if matches!(src, "llm_reparsed_reference" | "llm_search_result") {
                hv.and_then(|x| x.get("accepted_reference"))
            } else {
                hv.and_then(|x| x.get("candidate"))
            };
            if let Some(acc) = accepted.filter(|v| v.is_object()) {
                correct_candidate = Some(json!({
                    "title": acc.get("title").cloned().unwrap_or(Value::Null),
                    "authors": acc.get("authors").cloned().unwrap_or_else(|| json!([])),
                    "year": acc.get("year").cloned().unwrap_or(Value::Null),
                    "journal": acc.get("journal").cloned().unwrap_or(Value::Null),
                    "publisher": acc.get("publisher").cloned().unwrap_or(Value::Null),
                    "volume": acc.get("volume").cloned().unwrap_or(Value::Null),
                    "issue": acc.get("issue").cloned().unwrap_or(Value::Null),
                    "pages": acc.get("pages").cloned().unwrap_or(Value::Null),
                    "doi": acc.get("doi").cloned().unwrap_or(Value::Null),
                    "type": acc.get("type").cloned().unwrap_or(Value::Null),
                    "source_db": src,
                }));
            }
        }
        if correct_candidate.is_none() && sr_ident && matches!(sr_conf, "high" | "medium") {
            if let Some(corr) = sr.and_then(|x| x.get("corrected")).filter(|v| v.is_object()) {
                correct_candidate = Some(json!({
                    "title": corr.get("title").cloned().unwrap_or(Value::Null),
                    "authors": corr.get("authors").cloned().unwrap_or_else(|| json!([])),
                    "year": corr.get("year").cloned().unwrap_or(Value::Null),
                    "journal": corr.get("journal").cloned().unwrap_or(Value::Null),
                    "publisher": corr.get("publisher").cloned().unwrap_or(Value::Null),
                    "volume": corr.get("volume").cloned().unwrap_or(Value::Null),
                    "issue": corr.get("issue").cloned().unwrap_or(Value::Null),
                    "pages": corr.get("pages").cloned().unwrap_or(Value::Null),
                    "doi": corr.get("doi").cloned().unwrap_or(Value::Null),
                    "type": sr.and_then(|x| x.get("publication_type")).cloned().unwrap_or(Value::Null),
                    "source_db": "llm_search",
                }));
            }
        }

        let mismatch_details = correct_candidate.as_ref().map(|cc| {
            let ca = cc.get("authors").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("; ")).unwrap_or_default();
            let ys = if year.is_null() { String::new() } else { year.to_string() };
            let cys = cc.get("year").filter(|v| !v.is_null()).map(|v| v.to_string()).unwrap_or_default();
            json!({
                "title": classify_mismatch(&title, cc.get("title").and_then(|v| v.as_str()).unwrap_or("")),
                "authors": classify_mismatch(&authors.join("; "), &ca),
                "year": classify_mismatch(&ys, &cys),
                "journal": classify_mismatch(&journal, cc.get("journal").and_then(|v| v.as_str()).unwrap_or("")),
            })
        });

        let title_match = pick_comparison_field(cr, pm, s2, cn, "title_match");
        let authors_match = pick_comparison_field(cr, pm, s2, cn, "authors_match");
        let year_match = pick_comparison_field(cr, pm, s2, cn, "year_match");
        let mut journal_match = pick_comparison_field(cr, pm, s2, cn, "journal_match");

        let mut j_id_match = Value::Null;
        let mut j_style_match = Value::Null;
        if let Some(jre) = jr {
            if let Some(id) = jre.get("identity").and_then(|v| v.as_str()).filter(|s| matches!(*s, "identity" | "style" | "mismatch")) {
                j_id_match = json!(id);
                if matches!(id, "identity" | "style") && journal_match.as_str() == Some("mismatch") {
                    journal_match = json!("fuzzy");
                }
            }
            if let Some(st) = jre.get("style").and_then(|v| v.as_str()).filter(|s| matches!(*s, "nlm" | "iso" | "full" | "vancouver")) {
                j_style_match = json!(st);
            }
        }

        let suspected_reason = if matches!(status, "unmatched" | "error") {
            let (primary, _, _) = classify_reference(r, cr);
            json!(primary)
        } else {
            Value::Null
        };

        let confidence = if status != "verified" {
            Value::Null
        } else if src_parts.len() >= 2
            || (title_match.as_str() == Some("exact")
                && authors_match.as_str() == Some("exact")
                && year_match.as_bool() == Some(true))
        {
            json!("high")
        } else if matches!(title_match.as_str(), Some("exact" | "fuzzy")) {
            json!("medium")
        } else {
            json!("low")
        };

        let methods = [cr, pm, cn, s2]
            .into_iter()
            .flatten()
            .filter_map(|x| x.get("method").and_then(|v| v.as_str()))
            .collect::<Vec<_>>();
        let method = if methods.contains(&"doi") {
            json!("doi")
        } else if methods.contains(&"pmid") {
            json!("pmid")
        } else {
            methods.first().map(|s| json!(*s)).unwrap_or(Value::Null)
        };

        let llm_candidate = llm.map(|item| {
            let lp = item.get("parsed").unwrap_or(&Value::Null);
            json!({
                "title": clean_text(lp.get("title").and_then(|v| v.as_str()).unwrap_or("")),
                "book_title": clean_text(lp.get("book_title").and_then(|v| v.as_str()).unwrap_or("")),
                "authors": lp.get("authors").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).map(clean_text).collect::<Vec<_>>()).unwrap_or_default(),
                "year": lp.get("year").cloned().unwrap_or(Value::Null),
                "journal": clean_text(lp.get("journal").and_then(|v| v.as_str()).unwrap_or("")),
                "volume": lp.get("volume").cloned().unwrap_or(Value::Null),
                "issue": lp.get("issue").cloned().unwrap_or(Value::Null),
                "pages": lp.get("pages").cloned().unwrap_or(Value::Null),
                "doi": lp.get("doi").cloned().unwrap_or(Value::Null),
                "url": lp.get("url").cloned().unwrap_or(Value::Null),
                "publisher": clean_text(lp.get("publisher").and_then(|v| v.as_str()).unwrap_or("")),
                "editor": lp.get("editor").cloned().unwrap_or(Value::Null),
                "isbn": lp.get("isbn").cloned().unwrap_or(Value::Null),
                "type": lp.get("publication_type").cloned().unwrap_or(Value::Null),
                "confidence": item.get("confidence").cloned().unwrap_or(Value::Null),
                "warnings": item.get("warnings").cloned().unwrap_or_else(|| json!([])),
            })
        });

        let gb_cands = gb.and_then(|x| x.get("all_candidates")).cloned();
        let gb_count = gb_cands.as_ref().and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
        let needs_later_llm = flg
            .and_then(|x| x.get("llm_flags"))
            .and_then(|f| f.get("needs_later_llm_check"))
            .and_then(|b| b.as_bool())
            .unwrap_or(false);

        if def.is_some() { tab_deferred.push(rid.clone()); }
        if needs_later_llm { tab_later_llm.push(rid.clone()); }
        if llm_candidate.is_some() { tab_repaired.push(rid.clone()); }
        if gb_cands.as_ref().and_then(|v| v.as_array()).is_some_and(|a| !a.is_empty()) { tab_googlebooks.push(rid.clone()); }
        if status == "verified" {
            tab_verified.push(rid.clone());
        } else if suspicious_ids.contains(&rid) {
            tab_suspicious.push(rid.clone());
        } else if def.is_none() {
            tab_unmatched.push(rid.clone());
        }

        let warnings = build_warnings(r, cr, pm);
        let metadata_mismatches = build_mismatches(cr, pm);
        let mut card_val = json!({
            "reference_id": rid,
            "status": status,
            "best_source_db": best_source_db,
            "confidence": confidence,
            "method": method,
            "authors": authors,
            "year": year,
            "title": title,
            "journal": journal,
            "volume": volume,
            "issue": issue,
            "pages": pages,
            "doi": doi,
            "original_text": r.get("raw_text").and_then(|v| v.as_str()).unwrap_or(""),
            "parse_confidence": parse_confidence,
            "using_llm_parsed": using_llm_parsed,
            "correct_candidate": correct_candidate,
            "warnings": warnings,
            "metadata_mismatches": metadata_mismatches,
            "suspected_reason": suspected_reason,
            "mismatch_details": mismatch_details,
            "title_match": title_match,
            "authors_match": authors_match,
            "year_match": year_match,
            "journal_match": journal_match,
        });
        if let Some(co) = card_val.as_object_mut() {
            co.insert("crossref_status".to_string(), cr.and_then(|x| x.get("status")).cloned().unwrap_or(Value::Null));
            co.insert("crossref_method".to_string(), cr.and_then(|x| x.get("method")).cloned().unwrap_or(Value::Null));
            co.insert("pubmed_status".to_string(), pm.and_then(|x| x.get("status")).cloned().unwrap_or(Value::Null));
            co.insert("pubmed_method".to_string(), pm.and_then(|x| x.get("method")).cloned().unwrap_or(Value::Null));
            co.insert("cnii_status".to_string(), cn.and_then(|x| x.get("status")).cloned().unwrap_or(Value::Null));
            co.insert("cnii_method".to_string(), cn.and_then(|x| x.get("method")).cloned().unwrap_or(Value::Null));
            co.insert("s2_status".to_string(), s2.and_then(|x| x.get("status")).cloned().unwrap_or(Value::Null));
            co.insert("s2_method".to_string(), s2.and_then(|x| x.get("method")).cloned().unwrap_or(Value::Null));
            co.insert("llm_candidate".to_string(), llm_candidate.map(Value::from).unwrap_or(Value::Null));
            co.insert("human_verification_status".to_string(), hv_status.map(|s| json!(s)).unwrap_or(Value::Null));
            co.insert("human_verification_source".to_string(), hv_source.map(|s| json!(s)).unwrap_or(Value::Null));
            co.insert("llm_flags".to_string(), flg.and_then(|x| x.get("llm_flags")).cloned().unwrap_or(Value::Null));
            co.insert("later_check_targets".to_string(), flg.and_then(|x| x.get("later_check_targets")).cloned().unwrap_or(Value::Null));
            co.insert("journal_identity_match".to_string(), j_id_match);
            co.insert("journal_style_match".to_string(), j_style_match);
            co.insert("google_books_candidates".to_string(), gb_cands.unwrap_or(Value::Null));
            co.insert("best_google_books_candidate".to_string(), gb.and_then(|x| x.get("best_candidate")).cloned().unwrap_or(Value::Null));
            co.insert("google_books_candidate_count".to_string(), json!(gb_count));
            co.insert("search_suggestions".to_string(), ss.map(|x| json!({
                "suggested_sources": x.get("suggested_sources").cloned().unwrap_or_else(|| json!([])),
                "search_queries": x.get("search_queries").cloned().unwrap_or_else(|| json!([])),
                "notes": x.get("notes").cloned().unwrap_or_else(|| json!([])),
                "recommended_action": x.get("recommended_action").cloned().unwrap_or(Value::Null),
            })).unwrap_or(Value::Null));
            co.insert("deferred_info".to_string(), def.map(|x| json!({
                "reason": x.get("reason").cloned().unwrap_or(Value::Null),
                "note": x.get("note").cloned().unwrap_or(Value::Null),
                "deferred_at": x.get("deferred_at").cloned().unwrap_or(Value::Null),
            })).unwrap_or(Value::Null));
            co.insert("llm_search".to_string(), sr.map(|x| json!({
                "identified": x.get("identified").cloned().unwrap_or(Value::Null),
                "confidence": x.get("confidence").cloned().unwrap_or(Value::Null),
                "publication_type": x.get("publication_type").cloned().unwrap_or(Value::Null),
                "corrected": x.get("corrected").cloned().unwrap_or(Value::Null),
                "missing_doi_confirmed": x.get("missing_doi_confirmed").cloned().unwrap_or_else(|| json!(false)),
                "notes": x.get("notes").cloned().unwrap_or(Value::Null),
                "source_urls": x.get("source_urls").cloned().unwrap_or(Value::Null),
            })).unwrap_or(Value::Null));
        }
        cards.insert(rid, card_val);
    }

    let mut unmatched_breakdown: BTreeMap<String, usize> = BTreeMap::new();
    for rid in &tab_unmatched {
        let rsn = cards
            .get(rid)
            .and_then(|c| c.get("suspected_reason"))
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        *unmatched_breakdown.entry(rsn).or_insert(0) += 1;
    }

    let now = jst_now_iso();
    let viewer_data = json!({
        "summary": {
            "total": items.len(),
            "verified": tab_verified.len(),
            "unmatched": tab_unmatched.len(),
            "suspicious": tab_suspicious.len(),
            "repaired": tab_repaired.len(),
            "later_llm_check": tab_later_llm.len(),
            "deferred": tab_deferred.len(),
            "crossref_matched": tab_crossref.len(),
            "pubmed_matched": tab_pubmed.len(),
            "cnii_matched": tab_cinii.len(),
            "s2_matched": tab_s2.len(),
            "google_books_candidate_count": tab_googlebooks.len(),
            "unmatched_breakdown": unmatched_breakdown,
            "generated_at": now,
        },
        "tabs": {
            "verified": tab_verified,
            "unmatched": tab_unmatched,
            "suspicious": tab_suspicious,
            "repaired": tab_repaired,
            "later_llm": tab_later_llm,
            "crossref": tab_crossref,
            "pubmed": tab_pubmed,
            "cnii": tab_cinii,
            "semanticscholar": tab_s2,
            "googlebooks": tab_googlebooks,
            "deferred": tab_deferred,
        },
        "cards": cards,
    });

    println!("{}", json!({"event": "progress", "task": task_id, "step": "save", "percent": 80}));
    if let Err(e) = fs::write(
        citations_dir.join("citation_viewer_data.json"),
        serde_json::to_string_pretty(&viewer_data).unwrap_or_default(),
    ) {
        emit::fail("WRITE_ERROR", &format!("Failed to write citation_viewer_data.json: {}", e));
    }

    append_log(
        &proj_root.join("logs").join("citation_db.log"),
        &format!(
            "[{}] citation-viewer-data: total={}, verified={}, unmatched={}, suspicious={}\n",
            now, items.len(), tab_verified.len(), tab_unmatched.len(), tab_suspicious.len()
        ),
    );
    touch_project(&proj_path);

    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "total": items.len(),
            "verified": tab_verified.len(),
            "unmatched": tab_unmatched.len(),
            "suspicious": tab_suspicious.len(),
            "message": format!("Viewer data generated: {} references, {} verified, {} unmatched, {} suspicious.", items.len(), tab_verified.len(), tab_unmatched.len(), tab_suspicious.len()),
        })
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_classify_reference_and_mismatch() {
        let r = json!({
            "raw_text": "Smith (2020) My Book (Oxford University Press).",
            "parsed": {"title": "My Book Title Here", "authors": ["Smith"], "year": 2020}
        });
        let (primary, _, _) = classify_reference(&r, None);
        assert_eq!(primary, "book_or_chapter");
        assert_eq!(classify_mismatch("A &ndash; B", "A - B"), "formatting");
        assert_eq!(classify_mismatch("Alpha", "Beta"), "substantive");
    }

    #[test]
    fn test_build_warnings_and_mismatches() {
        let r = json!({
            "parse_confidence": "low",
            "parsed": {"doi": "10.1/short", "authors": ["Smith"], "journal": "Nature"}
        });
        let cr = json!({
            "method": "doi",
            "crossref_result": {"doi": "10.1/full", "authors": ["Jones"], "journal": "Science"},
            "comparison": {
                "title_match": "mismatch",
                "authors_match": "mismatch",
                "year_match": false,
                "journal_match": "mismatch",
                "metadata_errors": ["author mismatch"]
            }
        });
        let w = build_warnings(&r, Some(&cr), None);
        assert!(w.iter().any(|x| x.contains("著者が一致しない")));
        assert!(w.iter().any(|x| x.contains("出版年が一致しない")));
        assert!(w.iter().any(|x| x.contains("雑誌名が一致しない")));
        assert!(w.iter().any(|x| x.contains("解析精度が低い")));
        let m = build_mismatches(Some(&cr), None);
        assert_eq!(m, vec!["author mismatch".to_string()]);
    }
}
