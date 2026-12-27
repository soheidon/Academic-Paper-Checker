use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use chrono::{FixedOffset, Utc};
use serde_json::{json, Value};

use crate::citations_extract::{
    build_citation_contexts, extract_in_text_citations, split_references,
};
use crate::emit;

fn jst_now_iso() -> String {
    let jst = FixedOffset::east_opt(9 * 3600).expect("valid JST offset");
    Utc::now().with_timezone(&jst).to_rfc3339()
}

pub fn cmd_extract_citations(project_dir: &str) {
    let proj_path = Path::new(project_dir);
    let proj_json = proj_path.join("project.json");
    if !proj_json.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }
    let refs_path = proj_path.join("sections").join("references.txt");
    if !refs_path.is_file() {
        emit::fail(
            "NO_REFERENCES",
            "sections/references.txt not found. Run preprocess-sections first.",
        );
    }
    let ps_path = proj_path.join("lines").join("paragraph_sentence_map.json");
    if !ps_path.is_file() {
        emit::fail(
            "NO_PARAGRAPH_SENTENCE_MAP",
            "lines/paragraph_sentence_map.json not found. Run preprocess-numbering first.",
        );
    }
    let section_map_path = proj_path.join("sections").join("section_map.json");
    if !section_map_path.is_file() {
        emit::fail(
            "NO_SECTION_MAP",
            "section_map.json not found. Run preprocess-sections first.",
        );
    }

    let references_text = match fs::read_to_string(&refs_path) {
        Ok(s) => s,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read references.txt: {}", e)),
    };
    let ps_map: Value = match fs::read_to_string(&ps_path)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to parse paragraph_sentence_map.json"),
    };
    let section_map: Value = match fs::read_to_string(&section_map_path)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to parse section_map.json"),
    };

    let refs_split = split_references(&references_text);
    let in_text = extract_in_text_citations(&ps_map, &section_map);
    let contexts = build_citation_contexts(&refs_split, &in_text, &ps_map);

    let citations_dir = proj_path.join("citations");
    if let Err(e) = fs::create_dir_all(&citations_dir) {
        emit::fail(
            "WRITE_ERROR",
            &format!("Failed to create citations directory: {}", e),
        );
    }

    let outputs = [
        (
            "references_split.json",
            serde_json::to_string_pretty(&refs_split).unwrap_or_default(),
        ),
        (
            "in_text_citations.json",
            serde_json::to_string_pretty(&in_text).unwrap_or_default(),
        ),
        (
            "citation_contexts.json",
            serde_json::to_string_pretty(&contexts).unwrap_or_default(),
        ),
    ];
    for (fname, content) in outputs {
        let p = citations_dir.join(fname);
        if let Err(e) = fs::write(&p, content) {
            emit::fail(
                "WRITE_ERROR",
                &format!("Failed to write {}: {}", p.display(), e),
            );
        }
    }

    let ts = jst_now_iso();
    let log_path = proj_path.join("logs").join("preprocess.log");
    let _ = fs::create_dir_all(proj_path.join("logs"));
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
        let _ = writeln!(
            f,
            "[{}] extract-citations: references={}, citations={}",
            ts, refs_split.total_references, in_text.total_citations
        );
    }

    let mut proj: Value = match fs::read_to_string(&proj_json)
        .ok()
        .and_then(|c| serde_json::from_str::<Value>(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to read or parse project.json"),
    };
    if let Some(obj) = proj.as_object_mut() {
        obj.insert("updated_at".to_string(), json!(ts));
        if let Some(pp) = obj
            .entry("preprocess")
            .or_insert_with(|| json!({}))
            .as_object_mut()
        {
            pp.insert("citation_extraction_status".to_string(), json!("done"));
        }
    }
    if let Err(e) = fs::write(
        &proj_json,
        serde_json::to_string_pretty(&proj).unwrap_or_default(),
    ) {
        emit::fail(
            "WRITE_ERROR",
            &format!("Failed to update project.json: {}", e),
        );
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "extract-citations",
            "reference_count": refs_split.total_references,
            "citation_count": in_text.total_citations,
            "message": "Citation extraction complete.",
        })
    );
}

fn load_or_init_list(path: &Path, count_key: &str) -> Value {
    if path.is_file() {
        if let Ok(content) = fs::read_to_string(path) {
            if let Ok(val) = serde_json::from_str::<Value>(&content) {
                return val;
            }
        }
    }
    json!({ count_key: 0, "items": [] })
}

fn upsert_reference_entry(path: &Path, count_key: &str, reference_id: &str, entry: Value) {
    let mut data = load_or_init_list(path, count_key);
    let mut items: Vec<Value> = data
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    items.retain(|it| it.get("reference_id").and_then(|v| v.as_str()) != Some(reference_id));
    items.push(entry);
    let total = items.len();
    if let Some(obj) = data.as_object_mut() {
        obj.insert("items".to_string(), json!(items));
        obj.insert(count_key.to_string(), json!(total));
    }
    if let Some(parent) = path.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            emit::fail(
                "WRITE_ERROR",
                &format!("Failed to create directory {}: {}", parent.display(), e),
            );
        }
    }
    if let Err(e) = fs::write(path, serde_json::to_string_pretty(&data).unwrap_or_default()) {
        emit::fail(
            "WRITE_ERROR",
            &format!("Failed to write {}: {}", path.display(), e),
        );
    }
}

fn find_reference_raw_text(citations_dir: &Path, reference_id: &str) -> Option<String> {
    let refs_path = citations_dir.join("references_split.json");
    let content = fs::read_to_string(refs_path).ok()?;
    let refs: Value = serde_json::from_str(&content).ok()?;
    refs.get("items")?
        .as_array()?
        .iter()
        .find(|r| r.get("reference_id").and_then(|v| v.as_str()) == Some(reference_id))
        .and_then(|r| r.get("raw_text").and_then(|v| v.as_str()).map(String::from))
}

pub fn cmd_accept_reference_candidate(project_dir: &str, reference_id: &str, candidate_id: &str) {
    let proj_path = Path::new(project_dir);
    if !proj_path.join("project.json").is_file() {
        emit::fail("NO_PROJECT", "project.json not found.");
    }

    let search_dir = proj_path.join("citations").join("manual_search_candidates");
    let mut found: Option<Value> = None;
    if search_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&search_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|s| s.to_str()) != Some("json") {
                    continue;
                }
                let Ok(content) = fs::read_to_string(&p) else {
                    continue;
                };
                let Ok(data) = serde_json::from_str::<Value>(&content) else {
                    continue;
                };
                if data.get("reference_id").and_then(|v| v.as_str()) != Some(reference_id) {
                    continue;
                }
                if let Some(cands) = data.get("candidates").and_then(|v| v.as_array()) {
                    if let Some(cand) = cands
                        .iter()
                        .find(|c| c.get("candidate_id").and_then(|v| v.as_str()) == Some(candidate_id))
                    {
                        found = Some(cand.clone());
                        break;
                    }
                }
            }
        }
    }

    let Some(candidate) = found else {
        emit::fail(
            "CANDIDATE_NOT_FOUND",
            &format!("Candidate {} not found for {}", candidate_id, reference_id),
        );
    };

    let entry = json!({
        "reference_id": reference_id,
        "status": "human_verified",
        "source": "human_selected",
        "accepted_candidate_id": candidate_id,
        "accepted_at": jst_now_iso(),
        "candidate": candidate,
    });
    let hv_path = proj_path
        .join("citations")
        .join("human_verified_references.json");
    upsert_reference_entry(&hv_path, "total_verified", reference_id, entry);

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "accept-reference-candidate",
            "reference_id": reference_id,
            "candidate_id": candidate_id,
            "message": format!("Accepted candidate {} for {}", candidate_id, reference_id),
        })
    );
}

pub fn cmd_accept_reference_as_is(project_dir: &str, reference_id: &str, reason: &str) {
    let proj_path = Path::new(project_dir);
    if !proj_path.join("project.json").is_file() {
        emit::fail("NO_PROJECT", "project.json not found.");
    }
    let citations_dir = proj_path.join("citations");
    let refs_path = citations_dir.join("references_split.json");
    if !refs_path.is_file() {
        emit::fail("NO_REFERENCES_SPLIT", "citations/references_split.json not found.");
    }
    if find_reference_raw_text(&citations_dir, reference_id).is_none() {
        emit::fail(
            "REFERENCE_NOT_FOUND",
            &format!("Reference {} not found.", reference_id),
        );
    }

    let entry = json!({
        "reference_id": reference_id,
        "status": "accepted_as_is",
        "source": "manuscript_reference",
        "accepted_at": jst_now_iso(),
        "reason": reason,
    });
    upsert_reference_entry(
        &citations_dir.join("human_verified_references.json"),
        "total_verified",
        reference_id,
        entry,
    );

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "accept-reference-as-is",
            "reference_id": reference_id,
            "message": format!("Accepted {} as-is", reference_id),
        })
    );
}

pub fn cmd_accept_llm_reference_candidate(project_dir: &str, reference_id: &str) {
    let proj_path = Path::new(project_dir);
    if !proj_path.join("project.json").is_file() {
        emit::fail("NO_PROJECT", "project.json not found.");
    }
    let citations_dir = proj_path.join("citations");
    let llm_path = citations_dir.join("references_repaired_llm.json");
    if !llm_path.is_file() {
        emit::fail(
            "NO_LLM_REPAIR",
            "references_repaired_llm.json not found. Run repair-references-llm first.",
        );
    }
    let llm_data: Value = match fs::read_to_string(&llm_path)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to parse references_repaired_llm.json"),
    };
    let Some(llm_item) = llm_data
        .get("items")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|it| it.get("reference_id").and_then(|v| v.as_str()) == Some(reference_id))
        })
    else {
        emit::fail(
            "REFERENCE_NOT_FOUND",
            &format!("Reference {} not found in LLM-repaired data.", reference_id),
        );
    };

    let parsed = llm_item.get("parsed").cloned().unwrap_or_else(|| json!({}));
    let raw_text = find_reference_raw_text(&citations_dir, reference_id).unwrap_or_else(|| {
        llm_item
            .get("raw_reference_text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    });

    let entry = json!({
        "reference_id": reference_id,
        "status": "human_verified",
        "source": "llm_reparsed_reference",
        "accepted_at": jst_now_iso(),
        "accepted_reference": {
            "title": parsed.get("title").cloned().unwrap_or(Value::Null),
            "book_title": parsed.get("book_title").cloned().unwrap_or(Value::Null),
            "authors": parsed.get("authors").cloned().unwrap_or_else(|| json!([])),
            "year": parsed.get("year").cloned().unwrap_or(Value::Null),
            "journal": parsed.get("journal").cloned().unwrap_or(Value::Null),
            "publisher": parsed.get("publisher").cloned().unwrap_or(Value::Null),
            "volume": parsed.get("volume").cloned().unwrap_or(Value::Null),
            "issue": parsed.get("issue").cloned().unwrap_or(Value::Null),
            "pages": parsed.get("pages").cloned().unwrap_or(Value::Null),
            "doi": parsed.get("doi").cloned().unwrap_or(Value::Null),
            "url": parsed.get("url").cloned().unwrap_or(Value::Null),
            "isbn": parsed.get("isbn").cloned().unwrap_or(Value::Null),
            "type": parsed.get("publication_type").cloned().unwrap_or(Value::Null),
        },
        "raw_reference_text": raw_text,
        "llm_confidence": llm_item.get("confidence").cloned().unwrap_or(Value::Null),
        "llm_warnings": llm_item.get("warnings").cloned().unwrap_or_else(|| json!([])),
        "llm_flags": llm_item.get("flags").cloned().unwrap_or_else(|| json!({})),
    });

    upsert_reference_entry(
        &citations_dir.join("human_verified_references.json"),
        "total_verified",
        reference_id,
        entry,
    );

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "accept-llm-reference-candidate",
            "reference_id": reference_id,
            "message": format!("Accepted LLM candidate for {}", reference_id),
        })
    );
}

pub fn cmd_accept_llm_search_result(project_dir: &str, reference_id: &str) {
    let citations_dir = Path::new(project_dir).join("citations");
    let sr_path = citations_dir.join("references_searched_llm.json");
    if !sr_path.is_file() {
        emit::fail(
            "NO_SEARCH_RESULTS",
            "references_searched_llm.json not found. Run search-references-llm first.",
        );
    }
    let sr_data: Value = match fs::read_to_string(&sr_path)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to parse references_searched_llm.json"),
    };
    let Some(sr_item) = sr_data
        .get("items")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|it| it.get("reference_id").and_then(|v| v.as_str()) == Some(reference_id))
        })
    else {
        emit::fail(
            "REFERENCE_NOT_FOUND",
            &format!(
                "Reference {} not found in references_searched_llm.json",
                reference_id
            ),
        );
    };

    if !sr_item
        .get("identified")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        emit::fail(
            "NOT_IDENTIFIED",
            &format!(
                "Reference {} was not identified by LLM search. Cannot accept.",
                reference_id
            ),
        );
    }

    let corrected = sr_item.get("corrected").cloned().unwrap_or_else(|| json!({}));
    let entry = json!({
        "reference_id": reference_id,
        "status": "human_verified",
        "source": "llm_search_result",
        "accepted_at": jst_now_iso(),
        "accepted_reference": {
            "title": corrected.get("title").cloned().unwrap_or(Value::Null),
            "book_title": corrected.get("book_title").cloned().unwrap_or(Value::Null),
            "authors": corrected.get("authors").cloned().unwrap_or_else(|| json!([])),
            "year": corrected.get("year").cloned().unwrap_or(Value::Null),
            "journal": corrected.get("journal").cloned().unwrap_or(Value::Null),
            "publisher": corrected.get("publisher").cloned().unwrap_or(Value::Null),
            "volume": corrected.get("volume").cloned().unwrap_or(Value::Null),
            "issue": corrected.get("issue").cloned().unwrap_or(Value::Null),
            "pages": corrected.get("pages").cloned().unwrap_or(Value::Null),
            "doi": corrected.get("doi").cloned().unwrap_or(Value::Null),
            "url": corrected.get("url").cloned().unwrap_or(Value::Null),
            "isbn": corrected.get("isbn").cloned().unwrap_or(Value::Null),
            "type": sr_item.get("publication_type").cloned().unwrap_or(Value::Null),
        },
        "search_confidence": sr_item.get("confidence").cloned().unwrap_or(Value::Null),
        "search_notes": sr_item.get("notes").cloned().unwrap_or_else(|| json!("")),
        "search_source_urls": sr_item.get("source_urls").cloned().unwrap_or_else(|| json!([])),
    });

    upsert_reference_entry(
        &citations_dir.join("human_verified_references.json"),
        "total_verified",
        reference_id,
        entry,
    );

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "accept-llm-search-result",
            "reference_id": reference_id,
            "message": format!("Accepted LLM search result for {}", reference_id),
        })
    );
}

pub fn cmd_defer_reference(project_dir: &str, reference_id: &str, reason: &str, note: &str) {
    let proj_path = Path::new(project_dir);
    if !proj_path.join("project.json").is_file() {
        emit::fail("NO_PROJECT", "project.json not found.");
    }
    let citations_dir = proj_path.join("citations");
    let raw_text = find_reference_raw_text(&citations_dir, reference_id).unwrap_or_default();

    let entry = json!({
        "reference_id": reference_id,
        "deferred_at": jst_now_iso(),
        "reason": reason,
        "note": note,
        "raw_reference_text": raw_text,
    });
    upsert_reference_entry(
        &citations_dir.join("deferred_references.json"),
        "total_deferred",
        reference_id,
        entry,
    );

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "defer-reference",
            "reference_id": reference_id,
            "reason": reason,
            "message": format!("Deferred {} ({})", reference_id, reason),
        })
    );
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

fn val_to_str(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => {
            if *b {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Some(other) => other.to_string(),
    }
}

fn val_or_empty(v: Option<&Value>) -> Value {
    match v {
        None | Some(Value::Null) => json!(""),
        Some(Value::String(s)) if s.is_empty() => json!(""),
        Some(Value::Bool(false)) => json!(""),
        Some(Value::Number(n)) if n.as_f64() == Some(0.0) => json!(""),
        Some(other) => other.clone(),
    }
}

pub fn cmd_citation_db_unmatched_export(project_dir: &str, fmt: &str) {
    println!(
        "{}",
        json!({"event": "progress", "task": "unmatched-export", "step": "validate", "percent": 0})
    );
    if fmt != "csv" && fmt != "json" {
        emit::fail(
            "INVALID_FORMAT",
            &format!("Invalid format '{}'. Expected 'csv' or 'json'.", fmt),
        );
    }

    let proj_path = Path::new(project_dir);
    if !proj_path.join("project.json").is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }

    let citations_dir = proj_path.join("citations");
    let unmatched_path = citations_dir.join("db_unmatched_references.json");
    if !unmatched_path.is_file() {
        emit::fail(
            "NO_UNMATCHED",
            "citations/db_unmatched_references.json not found. Run citation-db-unmatched-report first.",
        );
    }

    println!(
        "{}",
        json!({"event": "progress", "task": "unmatched-export", "step": "load", "percent": 30})
    );

    let unmatched: Value = match fs::read_to_string(&unmatched_path)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to read or parse db_unmatched_references.json"),
    };

    let mut ref_map: std::collections::HashMap<String, Value> = std::collections::HashMap::new();
    let refs_path = citations_dir.join("references_split.json");
    if refs_path.is_file() {
        let refs: Value = match fs::read_to_string(&refs_path)
            .ok()
            .and_then(|c| serde_json::from_str(&c).ok())
        {
            Some(v) => v,
            None => emit::fail("READ_ERROR", "Failed to read or parse references_split.json"),
        };
        if let Some(arr) = refs.get("items").and_then(|v| v.as_array()) {
            for r in arr {
                if let Some(rid) = r.get("reference_id").and_then(|v| v.as_str()) {
                    ref_map.insert(rid.to_string(), r.clone());
                }
            }
        }
    }

    let items = unmatched
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut rows: Vec<Value> = Vec::with_capacity(items.len());
    for item in &items {
        let rid = item
            .get("reference_id")
            .and_then(|v| v.as_str())
            .unwrap_or("?");
        let ref_obj = ref_map.get(rid);
        let raw_text = ref_obj
            .and_then(|r| r.get("raw_text"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let parsed = ref_obj.and_then(|r| r.get("parsed"));
        let error_msg = item
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let status = item
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("unmatched");
        let self_contained = ref_obj
            .and_then(|r| r.get("self_contained_reference"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let parse_confidence = ref_obj
            .and_then(|r| r.get("parse_confidence"))
            .and_then(|v| v.as_str())
            .unwrap_or("");

        rows.push(json!({
            "reference_id": rid,
            "status": status,
            "raw_text": raw_text,
            "parsed_title": val_or_empty(parsed.and_then(|p| p.get("title"))),
            "parsed_journal": val_or_empty(parsed.and_then(|p| p.get("journal"))),
            "parsed_year": val_or_empty(parsed.and_then(|p| p.get("year"))),
            "parsed_volume": val_or_empty(parsed.and_then(|p| p.get("volume"))),
            "parsed_issue": val_or_empty(parsed.and_then(|p| p.get("issue"))),
            "parsed_pages": val_or_empty(parsed.and_then(|p| p.get("pages"))),
            "parsed_doi": val_or_empty(parsed.and_then(|p| p.get("doi"))),
            "parse_confidence": parse_confidence,
            "error": error_msg,
            "self_contained": self_contained,
            "contains_url": raw_text.contains("http://") || raw_text.contains("https://"),
            "contains_isbn": raw_text.to_uppercase().contains("ISBN"),
        }));
    }

    println!(
        "{}",
        json!({"event": "progress", "task": "unmatched-export", "step": "write", "percent": 70})
    );

    let out_path = if fmt == "json" {
        let p = citations_dir.join("unmatched_export.json");
        let payload = json!({
            "generated_at": jst_now_iso(),
            "total": rows.len(),
            "items": rows,
        });
        if let Err(e) = fs::write(&p, serde_json::to_string_pretty(&payload).unwrap_or_default()) {
            emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", p.display(), e));
        }
        p
    } else {
        let p = citations_dir.join("unmatched_export.csv");
        const HEADERS: &[&str] = &[
            "reference_id",
            "status",
            "raw_text",
            "parsed_title",
            "parsed_journal",
            "parsed_year",
            "parsed_volume",
            "parsed_issue",
            "parsed_pages",
            "parsed_doi",
            "parse_confidence",
            "error",
            "self_contained",
            "contains_url",
            "contains_isbn",
        ];
        // UTF-8 BOM matching Python's `utf-8-sig`
        let mut csv = String::from("\u{feff}");
        csv.push_str(&HEADERS.join(","));
        csv.push_str("\r\n");
        for row in &rows {
            let line = HEADERS
                .iter()
                .map(|h| csv_escape(&val_to_str(row.get(*h))))
                .collect::<Vec<_>>()
                .join(",");
            csv.push_str(&line);
            csv.push_str("\r\n");
        }
        if let Err(e) = fs::write(&p, csv) {
            emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", p.display(), e));
        }
        p
    };

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "unmatched-export",
            "total": rows.len(),
            "format": fmt,
            "output": out_path.to_string_lossy(),
            "message": format!("Exported {} unmatched references to {}", rows.len(), out_path.to_string_lossy()),
        })
    );
}

pub fn cmd_citation_db_crossref(project_dir: &str) {
    println!(
        "{}",
        json!({"event": "progress", "task": "citation-db-crossref", "step": "validate", "percent": 0})
    );
    let proj_path = Path::new(project_dir);
    let proj_json = proj_path.join("project.json");
    if !proj_json.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }
    let citations_dir = proj_path.join("citations");
    let refs_path = citations_dir.join("references_split.json");
    if !refs_path.is_file() {
        emit::fail(
            "NO_REFERENCES_SPLIT",
            "citations/references_split.json not found. Run extract-citations first.",
        );
    }

    println!(
        "{}",
        json!({"event": "progress", "task": "citation-db-crossref", "step": "load", "percent": 20})
    );
    let refs_split: Value = match fs::read_to_string(&refs_path)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to read or parse references_split.json"),
    };
    let ref_count = refs_split
        .get("total_references")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    println!(
        "{}",
        json!({"event": "progress", "task": "citation-db-crossref", "step": "verify", "percent": 40, "reference_count": ref_count})
    );
    let result = match crate::citations_db::crossref::verify_crossref(&refs_split) {
        Ok(r) => r,
        Err(e) => emit::fail("CITATION_DB_ERROR", &format!("Crossref verification failed: {}", e)),
    };

    println!(
        "{}",
        json!({"event": "progress", "task": "citation-db-crossref", "step": "save", "percent": 85})
    );
    if let Err(e) = fs::create_dir_all(&citations_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create citations dir: {}", e));
    }

    let items = result
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let verified: Vec<Value> = items
        .iter()
        .filter(|it| it.get("status").and_then(|v| v.as_str()) == Some("matched"))
        .cloned()
        .collect();
    let unmatched: Vec<Value> = items
        .iter()
        .filter(|it| it.get("status").and_then(|v| v.as_str()) != Some("matched"))
        .cloned()
        .collect();

    for (name, val) in [
        ("db_crossref_results.json", result.clone()),
        ("db_verified_references.json", json!({"items": verified})),
        ("db_unmatched_references.json", json!({"items": unmatched})),
    ] {
        let p = citations_dir.join(name);
        if let Err(e) = fs::write(&p, serde_json::to_string_pretty(&val).unwrap_or_default()) {
            emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", p.display(), e));
        }
    }

    let matched_count = result.get("matched_count").and_then(|v| v.as_u64()).unwrap_or(0);
    let unmatched_count = result.get("unmatched_count").and_then(|v| v.as_u64()).unwrap_or(0);
    let ts = jst_now_iso();

    let log_path = proj_path.join("logs").join("citation_db.log");
    let _ = fs::create_dir_all(proj_path.join("logs"));
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
        let _ = writeln!(
            f,
            "[{}] citation-db-crossref: matched={}, unmatched={}",
            ts, matched_count, unmatched_count
        );
    }

    let status_path = proj_path.join("status").join("task_status.json");
    if status_path.is_file() {
        if let Ok(content) = fs::read_to_string(&status_path) {
            if let Ok(mut st) = serde_json::from_str::<Value>(&content) {
                if let Some(obj) = st.as_object_mut() {
                    obj.insert("citation_db".to_string(), json!("done"));
                }
                if let Err(e) = fs::write(&status_path, serde_json::to_string_pretty(&st).unwrap_or_default()) {
                    emit::fail("WRITE_ERROR", &format!("Failed to update task_status.json: {}", e));
                }
            }
        }
    }

    let mut proj: Value = match fs::read_to_string(&proj_json)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to read or parse project.json"),
    };
    if let Some(obj) = proj.as_object_mut() {
        obj.insert("updated_at".to_string(), json!(ts));
    }
    if let Err(e) = fs::write(&proj_json, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to update project.json: {}", e));
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "citation-db-crossref",
            "matched": matched_count,
            "unmatched": unmatched_count,
            "message": "Crossref verification complete.",
        })
    );
}

fn merge_into_verified_references(
    citations_dir: &Path,
    db_result: &Value,
    db_source: &str,
    result_key: &str,
) {
    let verified_path = citations_dir.join("db_verified_references.json");
    let mut existing_map: std::collections::BTreeMap<String, Value> = std::collections::BTreeMap::new();

    if verified_path.is_file() {
        if let Ok(content) = fs::read_to_string(&verified_path) {
            if let Ok(existing) = serde_json::from_str::<Value>(&content) {
                if let Some(arr) = existing.get("items").and_then(|v| v.as_array()) {
                    for mut item in arr.iter().cloned() {
                        let Some(rid) = item.get("reference_id").and_then(|v| v.as_str()).map(String::from) else {
                            continue;
                        };
                        if item.get("sources").is_none() {
                            if let Some(obj) = item.as_object_mut() {
                                let src_name = obj
                                    .remove("db_source")
                                    .and_then(|v| v.as_str().map(String::from))
                                    .unwrap_or_else(|| "Crossref".to_string());
                                let res_val = obj
                                    .remove("crossref_result")
                                    .or_else(|| obj.remove("pubmed_result"))
                                    .unwrap_or(Value::Null);
                                let comp = obj.remove("comparison");
                                let mut src_entry = json!({ "db_source": src_name });
                                if let Some(so) = src_entry.as_object_mut() {
                                    let rk = if src_name == "Crossref" {
                                        "crossref_result"
                                    } else if src_name == "PubMed" {
                                        "pubmed_result"
                                    } else {
                                        "ss_result"
                                    };
                                    so.insert(rk.to_string(), res_val);
                                    if let Some(c) = comp {
                                        so.insert("comparison".to_string(), c);
                                    }
                                }
                                obj.insert("sources".to_string(), json!([src_entry]));
                            }
                        }
                        existing_map.insert(rid, item);
                    }
                }
            }
        }
    }

    if let Some(arr) = db_result.get("items").and_then(|v| v.as_array()) {
        for item in arr {
            if item.get("status").and_then(|v| v.as_str()) != Some("matched") {
                continue;
            }
            let Some(rid) = item.get("reference_id").and_then(|v| v.as_str()).map(String::from) else {
                continue;
            };
            let new_src = json!({
                "db_source": db_source,
                result_key: item.get(result_key).cloned().unwrap_or(Value::Null),
                "comparison": item.get("comparison").cloned().unwrap_or(Value::Null),
            });
            if let Some(existing) = existing_map.get_mut(&rid) {
                if let Some(obj) = existing.as_object_mut() {
                    let sources = obj.entry("sources".to_string()).or_insert_with(|| json!([]));
                    if let Some(sarr) = sources.as_array_mut() {
                        let already = sarr
                            .iter()
                            .any(|s| s.get("db_source").and_then(|v| v.as_str()) == Some(db_source));
                        if !already {
                            sarr.push(new_src);
                        }
                    }
                    obj.insert("status".to_string(), json!("matched"));
                }
            } else {
                let mut cloned = item.clone();
                if let Some(obj) = cloned.as_object_mut() {
                    obj.insert("sources".to_string(), json!([new_src]));
                }
                existing_map.insert(rid, cloned);
            }
        }
    }

    let consolidated = json!({ "items": existing_map.into_values().collect::<Vec<_>>() });
    if let Err(e) = fs::write(
        &verified_path,
        serde_json::to_string_pretty(&consolidated).unwrap_or_default(),
    ) {
        emit::fail(
            "WRITE_ERROR",
            &format!("Failed to write {}: {}", verified_path.display(), e),
        );
    }
}

pub fn cmd_citation_db_pubmed(project_dir: &str) {
    println!(
        "{}",
        json!({"event": "progress", "task": "citation-db-pubmed", "step": "validate", "percent": 0})
    );
    let proj_path = Path::new(project_dir);
    let proj_json = proj_path.join("project.json");
    if !proj_json.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }
    let citations_dir = proj_path.join("citations");
    let refs_path = citations_dir.join("references_split.json");
    if !refs_path.is_file() {
        emit::fail(
            "NO_REFERENCES_SPLIT",
            "citations/references_split.json not found. Run extract-citations first.",
        );
    }
    if crate::http_client::resolve_secret(None, None, Some("NCBI_API_KEY")).is_none() {
        emit::fail(
            "NCBI_API_KEY_MISSING",
            "NCBI_API_KEY environment variable is not set.",
        );
    }

    let refs_split: Value = match fs::read_to_string(&refs_path)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to read or parse references_split.json"),
    };

    println!(
        "{}",
        json!({"event": "progress", "task": "citation-db-pubmed", "step": "verify", "percent": 40})
    );
    let result = match crate::citations_db::pubmed::verify_pubmed(&refs_split) {
        Ok(r) => r,
        Err(e) => emit::fail("CITATION_DB_ERROR", &format!("PubMed verification failed: {}", e)),
    };

    if let Err(e) = fs::create_dir_all(&citations_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create citations dir: {}", e));
    }
    let items = result.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let unmatched: Vec<Value> = items
        .iter()
        .filter(|it| it.get("status").and_then(|v| v.as_str()) != Some("matched"))
        .cloned()
        .collect();
    for (name, val) in [
        ("db_pubmed_results.json", result.clone()),
        ("db_pubmed_unmatched.json", json!({"items": unmatched})),
    ] {
        let p = citations_dir.join(name);
        if let Err(e) = fs::write(&p, serde_json::to_string_pretty(&val).unwrap_or_default()) {
            emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", p.display(), e));
        }
    }
    merge_into_verified_references(&citations_dir, &result, "PubMed", "pubmed_result");

    let matched_count = result.get("matched_count").and_then(|v| v.as_u64()).unwrap_or(0);
    let unmatched_count = result.get("unmatched_count").and_then(|v| v.as_u64()).unwrap_or(0);
    let ts = jst_now_iso();
    let _ = fs::create_dir_all(proj_path.join("logs"));
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(proj_path.join("logs").join("citation_db.log")) {
        let _ = writeln!(f, "[{}] citation-db-pubmed: matched={}, unmatched={}", ts, matched_count, unmatched_count);
    }

    let mut proj: Value = match fs::read_to_string(&proj_json).ok().and_then(|c| serde_json::from_str(&c).ok()) {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to read or parse project.json"),
    };
    if let Some(obj) = proj.as_object_mut() {
        obj.insert("updated_at".to_string(), json!(ts));
    }
    if let Err(e) = fs::write(&proj_json, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to update project.json: {}", e));
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "citation-db-pubmed",
            "matched": matched_count,
            "unmatched": unmatched_count,
            "message": "PubMed verification complete.",
        })
    );
}

pub fn cmd_citation_db_semantic_scholar(
    project_dir: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
) {
    println!(
        "{}",
        json!({"event": "progress", "task": "citation-db-semantic-scholar", "step": "validate", "percent": 0})
    );
    let proj_path = Path::new(project_dir);
    let proj_json = proj_path.join("project.json");
    if !proj_json.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }
    let citations_dir = proj_path.join("citations");
    let refs_path = citations_dir.join("references_split.json");
    if !refs_path.is_file() {
        emit::fail(
            "NO_REFERENCES_SPLIT",
            "citations/references_split.json not found. Run extract-citations first.",
        );
    }

    let resolved_key = crate::http_client::resolve_secret(
        api_key,
        api_key_env,
        Some("SEMANTIC_SCHOLAR_API_KEY"),
    );
    if resolved_key.is_none() {
        println!(
            "{}",
            json!({"event": "progress", "task": "citation-db-semantic-scholar", "step": "skip", "percent": 100})
        );
        println!(
            "{}",
            json!({
                "event": "done",
                "task": "citation-db-semantic-scholar",
                "matched": 0,
                "unmatched": 0,
                "message": "Semantic Scholar API key not provided; skipping.",
            })
        );
        return;
    }

    let refs_split: Value = match fs::read_to_string(&refs_path)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to read or parse references_split.json"),
    };

    // Skip references already verified by Crossref/PubMed or matched by Google Books
    let mut skip_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    if let Ok(content) = fs::read_to_string(citations_dir.join("db_verified_references.json")) {
        if let Ok(v) = serde_json::from_str::<Value>(&content) {
            if let Some(arr) = v.get("items").and_then(|a| a.as_array()) {
                for it in arr {
                    if let Some(rid) = it.get("reference_id").and_then(|s| s.as_str()) {
                        skip_ids.insert(rid.to_string());
                    }
                }
            }
        }
    }
    if let Ok(content) = fs::read_to_string(citations_dir.join("db_google_books_candidates.json")) {
        if let Ok(v) = serde_json::from_str::<Value>(&content) {
            if let Some(arr) = v.get("items").and_then(|a| a.as_array()) {
                for it in arr {
                    let has_cand = it.get("best_candidate").is_some_and(|x| !x.is_null())
                        || it.get("all_candidates").and_then(|a| a.as_array()).is_some_and(|a| !a.is_empty());
                    if has_cand {
                        if let Some(rid) = it.get("reference_id").and_then(|s| s.as_str()) {
                            skip_ids.insert(rid.to_string());
                        }
                    }
                }
            }
        }
    }

    let all_items = refs_split.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let target_items: Vec<Value> = all_items
        .iter()
        .filter(|r| {
            r.get("reference_id")
                .and_then(|s| s.as_str())
                .map(|rid| !skip_ids.contains(rid))
                .unwrap_or(true)
        })
        .cloned()
        .collect();
    let skipped = all_items.len() - target_items.len();
    let filtered = json!({
        "total_references": target_items.len(),
        "items": target_items,
    });

    println!(
        "{}",
        json!({
            "event": "progress",
            "task": "citation-db-semantic-scholar",
            "step": "verify",
            "percent": 40,
            "reference_count": filtered["total_references"],
            "skipped_count": skipped,
            "total_count": all_items.len(),
        })
    );

    let result = match crate::citations_db::semantic_scholar::verify_semantic_scholar(
        &filtered,
        resolved_key.as_deref(),
    ) {
        Ok(r) => r,
        Err(e) => emit::fail(
            "CITATION_DB_ERROR",
            &format!("Semantic Scholar verification failed: {}", e),
        ),
    };

    if let Err(e) = fs::create_dir_all(&citations_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create citations dir: {}", e));
    }
    let items = result.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let unmatched: Vec<Value> = items
        .iter()
        .filter(|it| it.get("status").and_then(|v| v.as_str()) != Some("matched"))
        .cloned()
        .collect();
    for (name, val) in [
        ("db_semantic_scholar_results.json", result.clone()),
        ("db_semantic_scholar_unmatched.json", json!({"items": unmatched})),
    ] {
        let p = citations_dir.join(name);
        if let Err(e) = fs::write(&p, serde_json::to_string_pretty(&val).unwrap_or_default()) {
            emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", p.display(), e));
        }
    }
    merge_into_verified_references(&citations_dir, &result, "Semantic Scholar", "ss_result");

    let matched_count = result.get("matched_count").and_then(|v| v.as_u64()).unwrap_or(0);
    let unmatched_count = result.get("unmatched_count").and_then(|v| v.as_u64()).unwrap_or(0);
    let ts = jst_now_iso();
    let _ = fs::create_dir_all(proj_path.join("logs"));
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(proj_path.join("logs").join("citation_db.log")) {
        let _ = writeln!(f, "[{}] citation-db-semantic-scholar: matched={}, unmatched={}", ts, matched_count, unmatched_count);
    }

    let status_path = proj_path.join("status").join("task_status.json");
    if status_path.is_file() {
        if let Ok(content) = fs::read_to_string(&status_path) {
            if let Ok(mut st) = serde_json::from_str::<Value>(&content) {
                if let Some(obj) = st.as_object_mut() {
                    obj.insert("citation_db_semantic_scholar".to_string(), json!("done"));
                }
                if let Err(e) = fs::write(&status_path, serde_json::to_string_pretty(&st).unwrap_or_default()) {
                    emit::fail("WRITE_ERROR", &format!("Failed to update task_status.json: {}", e));
                }
            }
        }
    }

    let mut proj: Value = match fs::read_to_string(&proj_json).ok().and_then(|c| serde_json::from_str(&c).ok()) {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to read or parse project.json"),
    };
    if let Some(obj) = proj.as_object_mut() {
        obj.insert("updated_at".to_string(), json!(ts));
    }
    if let Err(e) = fs::write(&proj_json, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to update project.json: {}", e));
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "citation-db-semantic-scholar",
            "matched": matched_count,
            "unmatched": unmatched_count,
            "message": "Semantic Scholar verification complete.",
        })
    );
}

pub fn cmd_citation_db_cinii(project_dir: &str, appid: Option<&str>) {
    println!(
        "{}",
        json!({"event": "progress", "task": "citation-db-cinii", "step": "validate", "percent": 0})
    );
    let proj_path = Path::new(project_dir);
    let proj_json = proj_path.join("project.json");
    if !proj_json.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }
    let citations_dir = proj_path.join("citations");
    let refs_path = citations_dir.join("references_split.json");
    if !refs_path.is_file() {
        emit::fail(
            "NO_REFERENCES_SPLIT",
            "citations/references_split.json not found. Run extract-citations first.",
        );
    }

    let Some(appid_val) = appid.map(str::trim).filter(|s| !s.is_empty()) else {
        println!(
            "{}",
            json!({"event": "progress", "task": "citation-db-cinii", "step": "skip", "percent": 100})
        );
        println!(
            "{}",
            json!({
                "event": "done",
                "task": "citation-db-cinii",
                "matched": 0,
                "unmatched": 0,
                "message": "CiNii API appid not provided; skipping.",
            })
        );
        return;
    };

    let refs_split: Value = match fs::read_to_string(&refs_path)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to read or parse references_split.json"),
    };

    let mut skip_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    if let Ok(content) = fs::read_to_string(citations_dir.join("db_verified_references.json")) {
        if let Ok(v) = serde_json::from_str::<Value>(&content) {
            if let Some(arr) = v.get("items").and_then(|a| a.as_array()) {
                for it in arr {
                    if let Some(rid) = it.get("reference_id").and_then(|s| s.as_str()) {
                        skip_ids.insert(rid.to_string());
                    }
                }
            }
        }
    }
    if let Ok(content) = fs::read_to_string(citations_dir.join("db_google_books_candidates.json")) {
        if let Ok(v) = serde_json::from_str::<Value>(&content) {
            if let Some(arr) = v.get("items").and_then(|a| a.as_array()) {
                for it in arr {
                    let has_cand = it.get("best_candidate").is_some_and(|x| !x.is_null())
                        || it.get("all_candidates").and_then(|a| a.as_array()).is_some_and(|a| !a.is_empty());
                    if has_cand {
                        if let Some(rid) = it.get("reference_id").and_then(|s| s.as_str()) {
                            skip_ids.insert(rid.to_string());
                        }
                    }
                }
            }
        }
    }

    let all_items = refs_split.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let target_items: Vec<Value> = all_items
        .iter()
        .filter(|r| {
            r.get("reference_id")
                .and_then(|s| s.as_str())
                .map(|rid| !skip_ids.contains(rid))
                .unwrap_or(true)
        })
        .cloned()
        .collect();
    let filtered = json!({
        "total_references": target_items.len(),
        "items": target_items,
    });

    println!(
        "{}",
        json!({"event": "progress", "task": "citation-db-cinii", "step": "verify", "percent": 40, "reference_count": filtered["total_references"]})
    );
    let result = match crate::citations_db::cinii::verify_cinii(&filtered, appid_val) {
        Ok(r) => r,
        Err(e) => emit::fail("CITATION_DB_ERROR", &format!("CiNii verification failed: {}", e)),
    };

    if let Err(e) = fs::create_dir_all(&citations_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create citations dir: {}", e));
    }
    let items = result.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let unmatched: Vec<Value> = items
        .iter()
        .filter(|it| it.get("status").and_then(|v| v.as_str()) != Some("matched"))
        .cloned()
        .collect();
    for (name, val) in [
        ("db_cinii_results.json", result.clone()),
        ("db_cinii_unmatched.json", json!({"items": unmatched})),
    ] {
        let p = citations_dir.join(name);
        if let Err(e) = fs::write(&p, serde_json::to_string_pretty(&val).unwrap_or_default()) {
            emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", p.display(), e));
        }
    }
    merge_into_verified_references(&citations_dir, &result, "CiNii", "cinii_result");

    let matched_count = result.get("matched_count").and_then(|v| v.as_u64()).unwrap_or(0);
    let unmatched_count = result.get("unmatched_count").and_then(|v| v.as_u64()).unwrap_or(0);
    let ts = jst_now_iso();
    let _ = fs::create_dir_all(proj_path.join("logs"));
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(proj_path.join("logs").join("citation_db.log")) {
        let _ = writeln!(f, "[{}] citation-db-cinii: matched={}, unmatched={}", ts, matched_count, unmatched_count);
    }

    let status_path = proj_path.join("status").join("task_status.json");
    if status_path.is_file() {
        if let Ok(content) = fs::read_to_string(&status_path) {
            if let Ok(mut st) = serde_json::from_str::<Value>(&content) {
                if let Some(obj) = st.as_object_mut() {
                    obj.insert("citation_db_cinii".to_string(), json!("done"));
                }
                if let Err(e) = fs::write(&status_path, serde_json::to_string_pretty(&st).unwrap_or_default()) {
                    emit::fail("WRITE_ERROR", &format!("Failed to update task_status.json: {}", e));
                }
            }
        }
    }

    let mut proj: Value = match fs::read_to_string(&proj_json).ok().and_then(|c| serde_json::from_str(&c).ok()) {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to read or parse project.json"),
    };
    if let Some(obj) = proj.as_object_mut() {
        obj.insert("updated_at".to_string(), json!(ts));
    }
    if let Err(e) = fs::write(&proj_json, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to update project.json: {}", e));
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "citation-db-cinii",
            "matched": matched_count,
            "unmatched": unmatched_count,
            "message": "CiNii verification complete.",
        })
    );
}

pub fn cmd_citation_db_google_books(
    project_dir: &str,
    max_results: usize,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
) {
    println!(
        "{}",
        json!({"event": "progress", "task": "citation-db-google-books", "step": "validate", "percent": 0})
    );
    let proj_path = Path::new(project_dir);
    let proj_json = proj_path.join("project.json");
    if !proj_json.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }
    let citations_dir = proj_path.join("citations");
    let refs_path = citations_dir.join("references_split.json");
    if !refs_path.is_file() {
        emit::fail(
            "NO_REFERENCES_SPLIT",
            "citations/references_split.json not found. Run extract-citations first.",
        );
    }

    let resolved_key = crate::http_client::resolve_secret(
        api_key,
        api_key_env,
        Some("GOOGLE_BOOKS_API_KEY"),
    );

    let refs_split: Value = match fs::read_to_string(&refs_path)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to read or parse references_split.json"),
    };
    let llm_repairs: Option<Value> = fs::read_to_string(citations_dir.join("references_repaired_llm.json"))
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok());

    println!(
        "{}",
        json!({"event": "progress", "task": "citation-db-google-books", "step": "search", "percent": 30})
    );
    let result = match crate::citations_db::google_books::search_google_books(
        &refs_split,
        llm_repairs.as_ref(),
        resolved_key.as_deref(),
        max_results,
    ) {
        Ok(r) => r,
        Err(e) => emit::fail("CITATION_DB_ERROR", &format!("Google Books search failed: {}", e)),
    };

    if let Err(e) = fs::create_dir_all(&citations_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create citations dir: {}", e));
    }
    let gb_path = citations_dir.join("db_google_books_results.json");
    if let Err(e) = fs::write(&gb_path, serde_json::to_string_pretty(&result).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", gb_path.display(), e));
    }

    let total_searched = result.get("total_searched").and_then(|v| v.as_u64()).unwrap_or(0);
    let candidate_count = result.get("candidate_count").and_then(|v| v.as_u64()).unwrap_or(0);
    let no_candidate_count = result.get("no_candidate_count").and_then(|v| v.as_u64()).unwrap_or(0);
    let ts = jst_now_iso();

    let mut cand_items = Vec::new();
    if let Some(arr) = result.get("items").and_then(|v| v.as_array()) {
        for item in arr {
            let rid = item.get("reference_id").cloned().unwrap_or(Value::Null);
            let cands = item.get("candidates").and_then(|v| v.as_array()).cloned().unwrap_or_default();
            let best = cands.first().cloned();
            let status = if let Some(ref b) = best {
                let conf = b.get("confidence").and_then(|v| v.as_str()).unwrap_or("high");
                format!("book_candidate_{}", conf)
            } else {
                "no_google_books_candidate".to_string()
            };
            cand_items.push(json!({
                "reference_id": rid,
                "best_candidate": best,
                "all_candidates": cands,
                "status": status,
            }));
        }
    }
    let candidates_payload = json!({
        "total_searched": total_searched,
        "candidate_count": candidate_count,
        "no_candidate_count": no_candidate_count,
        "generated_at": ts,
        "items": cand_items,
    });
    let cand_path = citations_dir.join("db_google_books_candidates.json");
    if let Err(e) = fs::write(&cand_path, serde_json::to_string_pretty(&candidates_payload).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", cand_path.display(), e));
    }

    let _ = fs::create_dir_all(proj_path.join("logs"));
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(proj_path.join("logs").join("citation_db.log")) {
        let _ = writeln!(f, "[{}] citation-db-google-books: searched={}, candidates={}, no_candidate={}", ts, total_searched, candidate_count, no_candidate_count);
    }

    let status_path = proj_path.join("status").join("task_status.json");
    if status_path.is_file() {
        if let Ok(content) = fs::read_to_string(&status_path) {
            if let Ok(mut st) = serde_json::from_str::<Value>(&content) {
                if let Some(obj) = st.as_object_mut() {
                    obj.insert("google_books".to_string(), json!("done"));
                }
                if let Err(e) = fs::write(&status_path, serde_json::to_string_pretty(&st).unwrap_or_default()) {
                    emit::fail("WRITE_ERROR", &format!("Failed to update task_status.json: {}", e));
                }
            }
        }
    }

    let mut proj: Value = match fs::read_to_string(&proj_json).ok().and_then(|c| serde_json::from_str(&c).ok()) {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to read or parse project.json"),
    };
    if let Some(obj) = proj.as_object_mut() {
        obj.insert("updated_at".to_string(), json!(ts));
        obj.insert("google_books_done".to_string(), json!(true));
    }
    if let Err(e) = fs::write(&proj_json, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to update project.json: {}", e));
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "citation-db-google-books",
            "candidates_found": candidate_count,
            "no_candidate": no_candidate_count,
            "searched": total_searched,
            "message": format!("Google Books search complete: {} candidates found, {} with no candidates.", candidate_count, no_candidate_count),
        })
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_accept_and_defer_citations_flow() {
        let dir = tempdir().unwrap();
        let proj = dir.path();
        fs::write(proj.join("project.json"), "{}").unwrap();
        let cdir = proj.join("citations");
        fs::create_dir_all(cdir.join("manual_search_candidates")).unwrap();
        fs::write(
            cdir.join("references_split.json"),
            serde_json::to_string_pretty(&json!({
                "items": [
                    {"reference_id": "R001", "raw_text": "Smith (2022) paper"},
                    {"reference_id": "R002", "raw_text": "Gov report (2021)"}
                ]
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            cdir.join("manual_search_candidates/R001.json"),
            serde_json::to_string_pretty(&json!({
                "reference_id": "R001",
                "candidates": [{"candidate_id": "cand_1", "title": "Found"}]
            }))
            .unwrap(),
        )
        .unwrap();

        let pstr = proj.to_str().unwrap();
        cmd_accept_reference_candidate(pstr, "R001", "cand_1");
        cmd_accept_reference_as_is(pstr, "R002", "web source");
        cmd_defer_reference(pstr, "R002", "not_found", "revisit later");

        let hv: Value = serde_json::from_str(
            &fs::read_to_string(cdir.join("human_verified_references.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(hv["total_verified"], 2);
        let df: Value = serde_json::from_str(
            &fs::read_to_string(cdir.join("deferred_references.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(df["total_deferred"], 1);
        assert_eq!(df["items"][0]["reason"], "not_found");
    }

    #[test]
    fn test_unmatched_export_csv_and_json() {
        let dir = tempdir().unwrap();
        let proj = dir.path();
        fs::write(proj.join("project.json"), "{}").unwrap();
        let cdir = proj.join("citations");
        fs::create_dir_all(&cdir).unwrap();
        fs::write(
            cdir.join("references_split.json"),
            serde_json::to_string_pretty(&json!({
                "items": [{
                    "reference_id": "R001",
                    "raw_text": "Smith, \"Quoted\" (2022). https://example.com ISBN 1234",
                    "parse_confidence": "medium",
                    "parsed": {"title": "Study", "year": 2022}
                }]
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            cdir.join("db_unmatched_references.json"),
            serde_json::to_string_pretty(&json!({
                "items": [{"reference_id": "R001", "status": "unmatched", "error": "timeout"}]
            }))
            .unwrap(),
        )
        .unwrap();

        let pstr = proj.to_str().unwrap();
        cmd_citation_db_unmatched_export(pstr, "json");
        let j: Value = serde_json::from_str(
            &fs::read_to_string(cdir.join("unmatched_export.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(j["total"], 1);
        assert_eq!(j["items"][0]["parsed_year"], 2022);
        assert_eq!(j["items"][0]["contains_url"], true);
        assert_eq!(j["items"][0]["contains_isbn"], true);

        cmd_citation_db_unmatched_export(pstr, "csv");
        let csv_raw = fs::read_to_string(cdir.join("unmatched_export.csv")).unwrap();
        assert!(csv_raw.starts_with('\u{feff}'));
        assert!(csv_raw.contains("\"\"Quoted\"\""));
    }
}

pub fn cmd_search_reference_candidates(
    project_dir: &str,
    reference_id: &str,
    source: &str,
    fields: &str,
    max_results: usize,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
) {
    println!(
        "{}",
        json!({"event": "progress", "task": "search-reference-candidates", "step": "validate", "percent": 0})
    );
    let proj_path = Path::new(project_dir);
    let proj_json = proj_path.join("project.json");
    if !proj_json.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }

    let valid_sources = ["crossref", "pubmed", "google_books", "semantic_scholar", "cinii"];
    if !valid_sources.contains(&source) {
        emit::fail(
            "INVALID_SOURCE",
            &format!("Unknown source '{}'. Expected one of: crossref, pubmed, google_books, semantic_scholar, cinii.", source),
        );
    }

    let default_env = match source {
        "google_books" => Some("GOOGLE_BOOKS_API_KEY"),
        "semantic_scholar" => Some("SEMANTIC_SCHOLAR_API_KEY"),
        "cinii" => Some("CINII_APPID"),
        _ => None,
    };
    let resolved_key = crate::http_client::resolve_secret(api_key, api_key_env, default_env);

    println!(
        "{}",
        json!({
            "event": "progress",
            "task": "search-reference-candidates",
            "step": "search",
            "percent": 30,
            "reference_id": reference_id,
            "source": source,
            "fields": fields,
        })
    );

    let candidates = match crate::citations_db::manual_search::search_manual(
        proj_path,
        reference_id,
        source,
        fields,
        max_results,
        resolved_key.as_deref(),
    ) {
        Ok(c) => c,
        Err(e) => emit::fail("SEARCH_ERROR", &format!("Search failed: {}", e)),
    };

    println!(
        "{}",
        json!({"event": "progress", "task": "search-reference-candidates", "step": "save", "percent": 80})
    );

    for cand in &candidates {
        let mut ev = cand.clone();
        if let Some(obj) = ev.as_object_mut() {
            obj.insert("event".to_string(), json!("candidate"));
        }
        println!("{}", ev);
    }

    let out_dir = proj_path.join("citations").join("manual_search_candidates");
    if let Err(e) = fs::create_dir_all(&out_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create manual_search_candidates dir: {}", e));
    }
    let fhash = crate::citations_db::manual_search::fields_hash(source, fields);
    let out_name = format!("{}_{}_{}.json", reference_id, source, fhash);
    let out_path = out_dir.join(&out_name);
    let payload = json!({
        "reference_id": reference_id,
        "source": source,
        "fields": fields,
        "candidates": candidates,
        "generated_at": jst_now_iso(),
    });
    if let Err(e) = fs::write(&out_path, serde_json::to_string_pretty(&payload).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", out_path.display(), e));
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "search-reference-candidates",
            "reference_id": reference_id,
            "source": source,
            "candidate_count": candidates.len(),
            "saved_to": out_name,
            "message": format!("Found {} candidates for {}", candidates.len(), reference_id),
        })
    );
}
