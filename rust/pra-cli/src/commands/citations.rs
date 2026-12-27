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
