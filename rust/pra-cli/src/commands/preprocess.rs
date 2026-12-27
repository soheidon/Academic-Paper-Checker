use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use chrono::{FixedOffset, Utc};
use serde_json::{json, Value};

use crate::docx_reader::{
    build_parent_child_map, extract_docx_text, normalize_math_unicode,
    number_paragraphs_and_sentences, split_sections, ExtractResult,
};
use crate::emit;

fn jst_now_iso() -> String {
    let jst = FixedOffset::east_opt(9 * 3600).expect("valid JST offset");
    Utc::now().with_timezone(&jst).to_rfc3339()
}

fn append_log(proj_path: &Path, line: &str) {
    let log_path = proj_path.join("logs").join("preprocess.log");
    let _ = fs::create_dir_all(proj_path.join("logs"));
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
        let _ = writeln!(f, "{}", line);
    }
}

pub fn cmd_preprocess_docx(project_dir: &str) {
    let proj_path = Path::new(project_dir);
    let proj_json = proj_path.join("project.json");
    if !proj_json.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }
    let docx_path = proj_path.join("source").join("manuscript.docx");
    if !docx_path.is_file() {
        emit::fail(
            "NO_SOURCE_FILE",
            "source/manuscript.docx not found. Run attach-source first.",
        );
    }

    let result = match extract_docx_text(&docx_path) {
        Ok(r) => r,
        Err(e) => emit::fail("DOCX_READ_ERROR", &format!("Failed to read docx: {}", e)),
    };

    let full_text = result
        .paragraphs
        .iter()
        .map(|p| p.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if let Err(e) = fs::write(proj_path.join("manuscript_full.txt"), full_text) {
        emit::fail("WRITE_ERROR", &format!("Failed to write manuscript_full.txt: {}", e));
    }

    if let Err(e) = fs::write(
        proj_path.join("manuscript_full.json"),
        serde_json::to_string_pretty(&result).unwrap_or_default(),
    ) {
        emit::fail("WRITE_ERROR", &format!("Failed to write manuscript_full.json: {}", e));
    }

    // Update task_status.json
    let status_path = proj_path.join("status").join("task_status.json");
    if status_path.is_file() {
        if let Ok(mut status) = fs::read_to_string(&status_path)
            .ok()
            .and_then(|c| serde_json::from_str::<Value>(&c).ok())
            .ok_or(())
        {
            if let Some(obj) = status.as_object_mut() {
                obj.insert("preprocess".to_string(), json!("done"));
            }
            let _ = fs::write(
                &status_path,
                serde_json::to_string_pretty(&status).unwrap_or_default(),
            );
        }
    }

    let ts = jst_now_iso();
    if let Ok(mut proj) = fs::read_to_string(&proj_json)
        .ok()
        .and_then(|c| serde_json::from_str::<Value>(&c).ok())
        .ok_or(())
    {
        if let Some(obj) = proj.as_object_mut() {
            obj.insert("updated_at".to_string(), json!(ts));
            if let Some(pp) = obj.entry("preprocess").or_insert_with(|| json!({})).as_object_mut() {
                pp.insert("status".to_string(), json!("done"));
            }
        }
        let _ = fs::write(
            &proj_json,
            serde_json::to_string_pretty(&proj).unwrap_or_default(),
        );
    }

    append_log(
        proj_path,
        &format!(
            "[{}] preprocess-docx: paragraphs={}, chars={}",
            ts, result.paragraph_count, result.character_count
        ),
    );

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "preprocess-docx",
            "paragraph_count": result.paragraph_count,
            "character_count": result.character_count,
            "message": "docx preprocessing complete.",
        })
    );
}

pub fn cmd_preprocess_numbering(project_dir: &str) {
    let proj_path = Path::new(project_dir);
    let proj_json = proj_path.join("project.json");
    if !proj_json.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }
    let ms_path = proj_path.join("manuscript_full.json");
    if !ms_path.is_file() {
        emit::fail(
            "NO_MANUSCRIPT",
            "manuscript_full.json not found. Run preprocess-docx first.",
        );
    }

    let ms: ExtractResult = match fs::read_to_string(&ms_path)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to parse manuscript_full.json"),
    };

    let result = number_paragraphs_and_sentences(&ms.paragraphs);
    let lines_dir = proj_path.join("lines");
    if let Err(e) = fs::create_dir_all(&lines_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create lines directory: {}", e));
    }
    if let Err(e) = fs::write(
        lines_dir.join("paragraph_sentence_map.json"),
        serde_json::to_string_pretty(&result).unwrap_or_default(),
    ) {
        emit::fail("WRITE_ERROR", &format!("Failed to write paragraph_sentence_map.json: {}", e));
    }

    let ts = jst_now_iso();
    append_log(
        proj_path,
        &format!(
            "[{}] preprocess-numbering: paragraphs={}, sentences={}",
            ts, result.paragraph_count, result.sentence_count
        ),
    );

    if let Ok(mut proj) = fs::read_to_string(&proj_json)
        .ok()
        .and_then(|c| serde_json::from_str::<Value>(&c).ok())
        .ok_or(())
    {
        if let Some(obj) = proj.as_object_mut() {
            obj.insert("updated_at".to_string(), json!(ts));
            if let Some(pp) = obj.entry("preprocess").or_insert_with(|| json!({})).as_object_mut() {
                pp.insert("numbering_status".to_string(), json!("done"));
            }
        }
        let _ = fs::write(
            &proj_json,
            serde_json::to_string_pretty(&proj).unwrap_or_default(),
        );
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "preprocess-numbering",
            "paragraph_count": result.paragraph_count,
            "sentence_count": result.sentence_count,
            "message": "Paragraph and sentence numbering complete.",
        })
    );
}

pub fn cmd_preprocess_sections(project_dir: &str) {
    let proj_path = Path::new(project_dir);
    let proj_json = proj_path.join("project.json");
    if !proj_json.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }
    let ms_path = proj_path.join("manuscript_full.json");
    if !ms_path.is_file() {
        emit::fail(
            "NO_MANUSCRIPT",
            "manuscript_full.json not found. Run preprocess-docx first.",
        );
    }

    let ms: ExtractResult = match fs::read_to_string(&ms_path)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to parse manuscript_full.json"),
    };

    let result = split_sections(&ms.paragraphs);
    let sections_dir = proj_path.join("sections");
    if let Err(e) = fs::create_dir_all(&sections_dir) {
        emit::fail(
            "WRITE_ERROR",
            &format!("Failed to create sections directory: {}", e),
        );
    }

    for sec in &result.sections {
        let mut lines = Vec::new();
        for p in &sec.paragraphs {
            if p.text.trim().is_empty() {
                continue;
            }
            lines.push(format!("[P{}] {}", p.index + 1, p.text));
        }
        let normalized = normalize_math_unicode(&lines.join("\n"));
        let sec_path = sections_dir.join(format!("{}.txt", sec.name));
        if let Err(e) = fs::write(&sec_path, normalized) {
            emit::fail(
                "WRITE_ERROR",
                &format!("Failed to write section file {}: {}", sec_path.display(), e),
            );
        }
    }

    let pc = build_parent_child_map(&result.sections);
    let agg_dir = sections_dir.join("_aggregated");
    let mut agg_paths = std::collections::HashMap::new();

    for sec in &result.sections {
        if *pc.has_subsections.get(&sec.name).unwrap_or(&false) {
            let mut parts = Vec::new();
            if let Some(h) = &sec.heading {
                parts.push(h.clone());
            }
            if let Ok(ptxt) = fs::read_to_string(sections_dir.join(format!("{}.txt", sec.name))) {
                let t = ptxt.trim();
                if !t.is_empty() {
                    parts.push(t.to_string());
                }
            }
            if let Some(children) = pc.children_of.get(&sec.name) {
                for child in children {
                    if let Some(ch) = &child.heading {
                        let lv = child.level.unwrap_or(2);
                        let prefix = if lv >= 1 {
                            format!("{} ", "#".repeat((lv + 1) as usize))
                        } else {
                            "## ".to_string()
                        };
                        parts.push(format!("{}{}", prefix, ch));
                    }
                    if let Ok(ctxt) =
                        fs::read_to_string(sections_dir.join(format!("{}.txt", child.name)))
                    {
                        let t = ctxt.trim();
                        if !t.is_empty() {
                            parts.push(t.to_string());
                        }
                    }
                }
            }
            if !parts.is_empty() {
                if let Err(e) = fs::create_dir_all(&agg_dir) {
                    emit::fail(
                        "WRITE_ERROR",
                        &format!("Failed to create aggregated sections directory: {}", e),
                    );
                }
                let agg_text = format!("{}\n", normalize_math_unicode(&parts.join("\n\n")));
                let agg_path = agg_dir.join(format!("{}.txt", sec.name));
                if let Err(e) = fs::write(&agg_path, agg_text) {
                    emit::fail(
                        "WRITE_ERROR",
                        &format!(
                            "Failed to write aggregated section file {}: {}",
                            agg_path.display(),
                            e
                        ),
                    );
                }
                agg_paths.insert(
                    sec.name.clone(),
                    format!("sections/_aggregated/{}.txt", sec.name),
                );
            }
        }
    }

    let section_map = json!({
        "section_count": result.section_count,
        "sections": result.sections.iter().map(|s| {
            json!({
                "name": s.name,
                "heading": s.heading,
                "level": s.level,
                "parent_section": s.parent_section,
                "start_paragraph": s.start_paragraph,
                "end_paragraph": s.end_paragraph,
                "has_subsections": pc.has_subsections.get(&s.name).copied().unwrap_or(false),
                "aggregated_text_path": agg_paths.get(&s.name),
            })
        }).collect::<Vec<_>>(),
    });
    if let Err(e) = fs::write(
        sections_dir.join("section_map.json"),
        serde_json::to_string_pretty(&section_map).unwrap_or_default(),
    ) {
        emit::fail("WRITE_ERROR", &format!("Failed to write section_map.json: {}", e));
    }

    let ts = jst_now_iso();
    append_log(
        proj_path,
        &format!("[{}] preprocess-sections: sections={}", ts, result.section_count),
    );

    if let Ok(mut proj) = fs::read_to_string(&proj_json)
        .ok()
        .and_then(|c| serde_json::from_str::<Value>(&c).ok())
        .ok_or(())
    {
        if let Some(obj) = proj.as_object_mut() {
            obj.insert("updated_at".to_string(), json!(ts));
            if let Some(pp) = obj.entry("preprocess").or_insert_with(|| json!({})).as_object_mut() {
                pp.insert("sections_status".to_string(), json!("done"));
            }
        }
        let _ = fs::write(
            &proj_json,
            serde_json::to_string_pretty(&proj).unwrap_or_default(),
        );
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "preprocess-sections",
            "section_count": result.section_count,
            "message": "Section splitting complete.",
        })
    );
}
