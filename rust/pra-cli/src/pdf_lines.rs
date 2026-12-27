//! PDF line-number mapping & supplemental PDF text extraction via `pdfium-render`.
//!
//! Dynamically loads `pdfium.dll` from (in order):
//! 1. `<exe_dir>/pdfium.dll`
//! 2. `<exe_dir>/resources/pdfium.dll`
//! 3. `app/src-tauri/resources/pdfium.dll` (dev workspace)
//! 4. System library search path

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{FixedOffset, Utc};
use pdfium_render::prelude::*;
use regex::Regex;
use serde_json::{json, Value};

use crate::emit;
use crate::llm_prompts::truncate_chars;

fn jst_now_iso() -> String {
    let jst = FixedOffset::east_opt(9 * 3600).expect("valid JST offset");
    Utc::now().with_timezone(&jst).to_rfc3339()
}

fn candidate_pdfium_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            paths.push(dir.join("pdfium.dll"));
            paths.push(dir.join("resources").join("pdfium.dll"));
            if let Some(parent) = dir.parent() {
                paths.push(parent.join("resources").join("pdfium.dll"));
            }
        }
    }
    paths.push(PathBuf::from("app/src-tauri/resources/pdfium.dll"));
    paths.push(PathBuf::from("resources/pdfium.dll"));
    paths
}

pub fn bind_pdfium() -> Result<Pdfium, String> {
    for p in candidate_pdfium_paths() {
        if p.is_file() {
            if let Ok(bindings) = Pdfium::bind_to_library(&p) {
                return Ok(Pdfium::new(bindings));
            }
        }
    }
    Pdfium::bind_to_system_library()
        .map(Pdfium::new)
        .map_err(|e| format!("Failed to load pdfium.dll: {}", e))
}

/// Extract plain text from a PDF file using PDFium.
pub fn extract_pdf_text(pdf_path: &Path) -> Result<String, String> {
    let pdfium = bind_pdfium()?;
    let doc = pdfium
        .load_pdf_from_file(pdf_path, None)
        .map_err(|e| format!("Failed to open PDF {}: {}", pdf_path.display(), e))?;
    let mut pages = Vec::new();
    for page in doc.pages().iter() {
        if let Ok(txt) = page.text() {
            let s = txt.all();
            if !s.trim().is_empty() {
                pages.push(s);
            }
        }
    }
    Ok(pages.join("\n\n"))
}

pub fn normalize_for_matching(text: &str) -> String {
    let ws_re = Regex::new(r"\s+").unwrap();
    let pct_re = Regex::new(r"\s+([%‰°])").unwrap();
    let op_re = Regex::new(r"\s*([<>=±])\s*").unwrap();
    let punct_re = Regex::new(r"\s+([,.;:)])").unwrap();

    let s = ws_re.replace_all(text.trim(), " ").into_owned();
    let s = s.replace('-', " ");
    let s = pct_re.replace_all(&s, "$1").into_owned();
    let s = op_re.replace_all(&s, "$1").into_owned();
    let s = punct_re.replace_all(&s, "$1").into_owned();
    ws_re.replace_all(s.trim(), " ").into_owned()
}

#[derive(Debug, Clone)]
struct LineEntry {
    normalized: String,
    #[allow(dead_code)]
    text: String,
    #[allow(dead_code)]
    page: usize,
}

fn find_line_for_excerpt(target: &str, line_map: &BTreeMap<usize, LineEntry>) -> (Option<usize>, String) {
    let norm = normalize_for_matching(target);
    let words: Vec<&str> = norm.split_whitespace().collect();
    if words.is_empty() {
        return (None, "none".to_string());
    }

    if words.len() <= 2 {
        let phrase = words.join(" ");
        for (lnum, info) in line_map {
            if info.normalized.contains(&phrase) {
                return (Some(*lnum), "short".to_string());
            }
        }
        if words.len() == 1 {
            let wl = words[0].to_lowercase();
            for (lnum, info) in line_map {
                if info.normalized.to_lowercase().contains(&wl) {
                    return (Some(*lnum), "short".to_string());
                }
            }
        }
        return (None, "none".to_string());
    }

    for window in [8usize, 5, 3] {
        if words.len() < window {
            continue;
        }
        for i in 0..=(words.len() - window) {
            let phrase = words[i..i + window].join(" ");
            for (lnum, info) in line_map {
                if info.normalized.contains(&phrase) {
                    return (Some(*lnum), "ngram".to_string());
                }
            }
        }
    }

    let excerpt_set: HashSet<&str> = words.into_iter().collect();
    let mut best_lnum: Option<usize> = None;
    let mut best_overlap: usize = 1;
    for (lnum, info) in line_map {
        let line_set: HashSet<&str> = info.normalized.split_whitespace().collect();
        let overlap = excerpt_set.intersection(&line_set).count();
        if overlap > best_overlap {
            best_overlap = overlap;
            best_lnum = Some(*lnum);
        }
    }
    if let Some(ln) = best_lnum {
        (Some(ln), format!("overlap({})", best_overlap))
    } else {
        (None, "none".to_string())
    }
}

fn is_meta_excerpt(target_norm: &str, manuscript_full_norm: &str) -> bool {
    let words: Vec<&str> = target_norm.split_whitespace().collect();
    if words.len() < 3 {
        return false;
    }
    for i in 0..=(words.len() - 3) {
        let tri = words[i..i + 3].join(" ");
        if manuscript_full_norm.contains(&tri) {
            return false;
        }
    }
    true
}

fn extract_page_words(page: &PdfPage) -> Vec<(f32, f32, String)> {
    // Returns (y_top, x0, text) in top-left origin points (matching PyMuPDF)
    let page_h = page.height().value;
    let Ok(page_text) = page.text() else {
        return Vec::new();
    };
    let mut words: Vec<(f32, f32, String)> = Vec::new();
    let mut cur_word = String::new();
    let mut cur_x0: f32 = 0.0;
    let mut cur_y_top: f32 = 0.0;

    let flush = |w: &mut String, x0: f32, y_top: f32, out: &mut Vec<(f32, f32, String)>| {
        let trimmed = w.trim();
        if !trimmed.is_empty() {
            out.push((y_top, x0, trimmed.to_string()));
        }
        w.clear();
    };

    for ch in page_text.chars().iter() {
        let Some(c) = ch.unicode_char() else {
            flush(&mut cur_word, cur_x0, cur_y_top, &mut words);
            continue;
        };
        if c.is_whitespace() {
            flush(&mut cur_word, cur_x0, cur_y_top, &mut words);
            continue;
        }
        if let Ok(bounds) = ch.tight_bounds() {
            let x0 = bounds.left().value;
            let y_top = page_h - bounds.top().value;
            if cur_word.is_empty() {
                cur_x0 = x0;
                cur_y_top = y_top;
            } else if (y_top - cur_y_top).abs() > 6.0 {
                flush(&mut cur_word, cur_x0, cur_y_top, &mut words);
                cur_x0 = x0;
                cur_y_top = y_top;
            }
            cur_word.push(c);
        } else {
            cur_word.push(c);
        }
    }
    flush(&mut cur_word, cur_x0, cur_y_top, &mut words);
    words
}

pub fn cmd_get_line_numbers(project_dir: &str) {
    let task_id = "get-line-numbers";
    let proj_root = Path::new(project_dir);
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0}));

    let proj_path = proj_root.join("project.json");
    if !proj_path.is_file() {
        emit::fail("NO_PROJECT", "project.json not found.");
    }
    let proj_text = match fs::read_to_string(&proj_path) {
        Ok(s) => s,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read project.json: {}", e)),
    };
    let proj: Value = match serde_json::from_str(&proj_text) {
        Ok(v) => v,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to parse project.json: {}", e)),
    };

    let pdf_rel = proj
        .get("source")
        .and_then(|s| s.get("pdf_path"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if pdf_rel.is_empty() {
        emit::fail("NO_PDF", "No line-numbered PDF found in project.");
    }
    let pdf_abs = proj_root.join(pdf_rel);
    if !pdf_abs.is_file() {
        emit::fail("NO_PDF", &format!("PDF not found: {}", pdf_abs.display()));
    }

    let ms_path = proj_root.join("manuscript_full.json");
    if !ms_path.is_file() {
        emit::fail("NO_MANUSCRIPT", "manuscript_full.json not found.");
    }
    let ms_text = match fs::read_to_string(&ms_path) {
        Ok(s) => s,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read manuscript_full.json: {}", e)),
    };
    let manuscript: Value = match serde_json::from_str(&ms_text) {
        Ok(v) => v,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to parse manuscript_full.json: {}", e)),
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "collect_excerpts", "percent": 10}));
    let mut excerpts: Vec<Value> = Vec::new();
    for cname in [
        "structure",
        "expression",
        "methods_stats",
        "logic_argument",
        "figure_table",
        "ethics",
    ] {
        let mp = proj_root.join("outputs").join(cname).join("merged.section.json");
        if !mp.is_file() {
            continue;
        }
        if let Ok(text) = fs::read_to_string(&mp) {
            if let Ok(merged) = serde_json::from_str::<Value>(&text) {
                if let Some(comments) = merged.get("comments").and_then(|v| v.as_array()) {
                    for c in comments {
                        let loc = c.get("location").unwrap_or(&Value::Null);
                        let excerpt = loc.get("text_excerpt").and_then(|v| v.as_str()).unwrap_or("").trim();
                        if excerpt.is_empty() {
                            continue;
                        }
                        excerpts.push(json!({
                            "check": cname,
                            "comment_id": c.get("comment_id").and_then(|v| v.as_str()).unwrap_or(""),
                            "paragraph_start": loc.get("paragraph_start").cloned().unwrap_or(Value::Null),
                            "text_excerpt": excerpt,
                        }));
                    }
                }
            }
        }
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "parse_pdf", "percent": 30, "excerpt_count": excerpts.len()}));
    let pdfium = match bind_pdfium() {
        Ok(p) => p,
        Err(e) => emit::fail("PDFIUM_ERROR", &e),
    };
    let doc = match pdfium.load_pdf_from_file(&pdf_abs, None) {
        Ok(d) => d,
        Err(e) => emit::fail("PDF_OPEN_ERROR", &format!("Failed to open PDF: {}", e)),
    };

    let mut line_map: BTreeMap<usize, LineEntry> = BTreeMap::new();
    for (page_idx, page) in doc.pages().iter().enumerate() {
        let words = extract_page_words(&page);
        let mut margin_candidates: Vec<(f32, usize)> = Vec::new();
        let mut body_words: Vec<(f32, f32, String)> = Vec::new();

        for (y0, x0, text) in words {
            if x0 < 40.0 {
                let s = text.trim();
                let num_str = s.trim_end_matches(|c| c == '.' || c == '\'' || c == '"');
                if !num_str.is_empty() && num_str.chars().all(|c| c.is_ascii_digit()) {
                    if let Ok(n) = num_str.parse::<usize>() {
                        margin_candidates.push((y0, n));
                    }
                }
            } else if x0 > 45.0 {
                body_words.push((y0, x0, text));
            }
        }

        if body_words.is_empty() {
            continue;
        }
        body_words.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

        const Y_TOLERANCE: f32 = 8.0;
        let mut current_lines: Vec<(f32, String)> = Vec::new();
        let mut line_words: Vec<String> = Vec::new();
        let mut current_y = body_words[0].0;

        for (y, _x0, text) in body_words {
            if y - current_y > Y_TOLERANCE {
                current_lines.push((current_y, line_words.join(" ")));
                line_words = vec![text];
                current_y = y;
            } else {
                line_words.push(text);
                if (y - current_y).abs() >= (y - (current_y + Y_TOLERANCE)).abs() {
                    current_y = y;
                }
            }
        }
        if !line_words.is_empty() {
            current_lines.push((current_y, line_words.join(" ")));
        }

        margin_candidates.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        for (ly, ltext) in current_lines {
            let mut best_num: Option<usize> = None;
            let mut best_dist: f32 = f32::INFINITY;
            for (my, mnum) in &margin_candidates {
                let d = (my - ly).abs();
                if d < best_dist && d < 60.0 {
                    best_dist = d;
                    best_num = Some(*mnum);
                }
            }
            if let Some(n) = best_num {
                line_map.insert(
                    n,
                    LineEntry {
                        normalized: normalize_for_matching(&ltext),
                        text: ltext,
                        page: page_idx + 1,
                    },
                );
            }
        }
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "match_excerpts", "percent": 60, "line_count": line_map.len()}));

    let paragraphs = manuscript
        .get("paragraphs")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut para_texts: BTreeMap<usize, String> = BTreeMap::new();
    for p in &paragraphs {
        if let Some(idx) = p.get("index").and_then(|v| v.as_u64()) {
            let t = p.get("text").and_then(|v| v.as_str()).unwrap_or("").trim();
            if !t.is_empty() {
                para_texts.insert(idx as usize + 1, normalize_for_matching(t));
            }
        }
    }
    let manuscript_full_norm = para_texts.values().cloned().collect::<Vec<_>>().join(" ");

    let mut para_line: BTreeMap<usize, usize> = BTreeMap::new();
    let mut comment_line: BTreeMap<String, usize> = BTreeMap::new();
    let mut meta_comment_ids: Vec<String> = Vec::new();

    for ex in &excerpts {
        let target = ex.get("text_excerpt").and_then(|v| v.as_str()).unwrap_or("");
        let pstart = ex.get("paragraph_start").and_then(|v| v.as_u64()).map(|n| n as usize);
        let cid = ex.get("comment_id").and_then(|v| v.as_str()).unwrap_or("");
        let target_norm = normalize_for_matching(target);

        if is_meta_excerpt(&target_norm, &manuscript_full_norm) {
            if !cid.is_empty() {
                meta_comment_ids.push(cid.to_string());
            }
            continue;
        }
        let (lnum, _method) = find_line_for_excerpt(target, &line_map);
        if let Some(ps) = pstart {
            if let Some(ln) = lnum {
                para_line.insert(ps, ln);
            }
        } else if let Some(ln) = lnum {
            if !cid.is_empty() {
                comment_line.insert(cid.to_string(), ln);
            }
            let tset: HashSet<&str> = target_norm.split_whitespace().collect();
            let mut best_p: Option<usize> = None;
            let mut best_ov = 2usize;
            for (pn, pt) in &para_texts {
                if para_line.contains_key(pn) {
                    continue;
                }
                let pset: HashSet<&str> = pt.split_whitespace().collect();
                let ov = tset.intersection(&pset).count();
                if ov > best_ov {
                    best_ov = ov;
                    best_p = Some(*pn);
                }
            }
            if let Some(bp) = best_p {
                para_line.insert(bp, ln);
            }
        }
    }

    for p in &paragraphs {
        let Some(idx) = p.get("index").and_then(|v| v.as_u64()) else { continue };
        let pnum = idx as usize + 1;
        if para_line.contains_key(&pnum) {
            continue;
        }
        let text = p.get("text").and_then(|v| v.as_str()).unwrap_or("").trim();
        if text.is_empty() {
            continue;
        }
        if let (Some(ln), _) = find_line_for_excerpt(text, &line_map) {
            para_line.insert(pnum, ln);
        }
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "save", "percent": 90, "mapped_count": para_line.len()}));

    let mut finding_matches = serde_json::Map::new();
    for ex in &excerpts {
        let cid = ex.get("comment_id").and_then(|v| v.as_str()).unwrap_or("");
        if cid.is_empty() {
            continue;
        }
        let pstart = ex.get("paragraph_start").and_then(|v| v.as_u64()).map(|n| n as usize);
        let lnum = comment_line
            .get(cid)
            .copied()
            .or_else(|| pstart.and_then(|ps| para_line.get(&ps).copied()));
        if let Some(ln) = lnum {
            let target = ex.get("text_excerpt").and_then(|v| v.as_str()).unwrap_or("");
            let (_, method) = find_line_for_excerpt(target, &line_map);
            let assigned = if let Some(ps) = pstart {
                Some(ps)
            } else {
                let tn = normalize_for_matching(target);
                let tset: HashSet<&str> = tn.split_whitespace().collect();
                let mut best_p = None;
                let mut best_ov = 2usize;
                for (pn, pt) in &para_texts {
                    let pset: HashSet<&str> = pt.split_whitespace().collect();
                    let ov = tset.intersection(&pset).count();
                    if ov > best_ov {
                        best_ov = ov;
                        best_p = Some(*pn);
                    }
                }
                best_p
            };
            finding_matches.insert(
                cid.to_string(),
                json!({
                    "line": ln,
                    "method": method,
                    "paragraph": assigned,
                    "excerpt": truncate_chars(target, 100),
                }),
            );
        }
    }

    let mapping_json: serde_json::Map<String, Value> = para_line
        .iter()
        .map(|(k, v)| (k.to_string(), json!(*v)))
        .collect();
    let comment_map_json: serde_json::Map<String, Value> = comment_line
        .iter()
        .map(|(k, v)| (k.clone(), json!(*v)))
        .collect();

    let out = json!({
        "generated_at": jst_now_iso(),
        "paragraph_count": paragraphs.len(),
        "mapped_count": para_line.len(),
        "total_pdf_lines": line_map.len(),
        "mapping": mapping_json,
        "comment_line_map": comment_map_json,
        "finding_matches": finding_matches,
        "meta_comment_ids": meta_comment_ids,
    });

    let out_dir = proj_root.join("lines");
    if let Err(e) = fs::create_dir_all(&out_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create lines dir: {}", e));
    }
    if let Err(e) = fs::write(
        out_dir.join("paragraph_line_map.json"),
        serde_json::to_string_pretty(&out).unwrap_or_default(),
    ) {
        emit::fail("WRITE_ERROR", &format!("Failed to write paragraph_line_map.json: {}", e));
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "mapped_count": para_line.len(),
            "total_paragraphs": paragraphs.len(),
            "message": format!("Mapped {}/{} paragraphs to PDF line numbers.", para_line.len(), paragraphs.len()),
        })
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_and_find_line_for_excerpt() {
        assert_eq!(normalize_for_matching("cross-species  81.3 % , p < 0.05"), "cross species 81.3%, p<0.05");
        let mut lm = BTreeMap::new();
        lm.insert(
            12,
            LineEntry {
                normalized: normalize_for_matching("We observed a significant cross-species difference in behavior"),
                text: "We observed a significant cross-species difference in behavior".to_string(),
                page: 1,
            },
        );
        let (ln, method) = find_line_for_excerpt("significant cross-species difference in", &lm);
        assert_eq!(ln, Some(12));
        assert_eq!(method, "ngram");
        let (ln2, method2) = find_line_for_excerpt("behavior", &lm);
        assert_eq!(ln2, Some(12));
        assert_eq!(method2, "short");
    }
}
