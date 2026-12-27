use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use chrono::{FixedOffset, Utc};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::emit;

const VALID_CHECKS: &[&str] = &[
    "structure",
    "expression",
    "methods_stats",
    "logic_argument",
    "figure_table",
    "ethics",
    "citation",
    "originality",
];

fn jst_now_iso() -> String {
    let jst = FixedOffset::east_opt(9 * 3600).expect("valid JST offset");
    Utc::now().with_timezone(&jst).to_rfc3339()
}

pub fn is_under_release(path: &str) -> bool {
    let normalized = Path::new(path)
        .canonicalize()
        .unwrap_or_else(|_| Path::new(path).to_path_buf())
        .to_string_lossy()
        .replace('\\', "/")
        .to_lowercase();
    normalized.split('/').any(|part| part == "release")
}

pub fn compute_sha256(filepath: &Path) -> Result<String, String> {
    let mut file = File::open(filepath).map_err(|e| format!("Failed to open file: {}", e))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Failed to read file: {}", e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn validate_input_files(docx_path: &str, pdf_path: Option<&str>) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();

    let docx = Path::new(docx_path);
    if !docx.is_file() {
        errors.push(format!("docx file not found: {}", docx_path));
    } else {
        if !docx_path.to_lowercase().ends_with(".docx") {
            errors.push(format!("docx file extension is not .docx: {}", docx_path));
        }
        if fs::metadata(docx).map(|m| m.len()).unwrap_or(0) == 0 {
            errors.push(format!("docx file is empty: {}", docx_path));
        }
    }

    if let Some(pdf_str) = pdf_path {
        if !pdf_str.is_empty() {
            let pdf = Path::new(pdf_str);
            if !pdf.is_file() {
                errors.push(format!("PDF file not found: {}", pdf_str));
            } else {
                if !pdf_str.to_lowercase().ends_with(".pdf") {
                    errors.push(format!("PDF file extension is not .pdf: {}", pdf_str));
                }
                if fs::metadata(pdf).map(|m| m.len()).unwrap_or(0) == 0 {
                    errors.push(format!("PDF file is empty: {}", pdf_str));
                }
            }
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

pub fn cmd_healthcheck() {
    let ev = json!({
        "event": "healthcheck",
        "status": "ok",
        "engine": "rust",
        "package_version": env!("CARGO_PKG_VERSION"),
    });
    println!("{}", ev);
}

pub fn cmd_check_env(name: &str) {
    let is_set = std::env::var(name)
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    let ev = json!({
        "event": "env_check",
        "name": name,
        "set": is_set,
    });
    println!("{}", ev);
}

pub fn cmd_init_project(project_dir: &str) {
    println!(
        "{}",
        json!({"event": "progress", "task": "init-project", "step": "validate", "percent": 0})
    );

    if is_under_release(project_dir) {
        emit::fail(
            "RELEASE_FOLDER_REJECTED",
            "Project folder must not be inside a release/ directory.",
        );
    }

    let proj_path = Path::new(project_dir);
    let proj_json_path = proj_path.join("project.json");
    if proj_json_path.is_file() {
        emit::fail(
            "PROJECT_EXISTS",
            "このフォルダには既にプロジェクトがあります。別のフォルダを選ぶか、GUIの「既存プロジェクトを開く」を使用してください。 project.json already exists. Use an empty folder for new project, or open as existing project.",
        );
    }

    println!(
        "{}",
        json!({"event": "progress", "task": "init-project", "step": "create_dirs", "percent": 10})
    );

    if let Err(e) = fs::create_dir_all(proj_path) {
        emit::fail("CREATE_DIR_FAILED", &format!("Failed to create project dir: {}", e));
    }

    let dirs = [
        "source",
        "source/supplemental",
        "sections",
        "citations",
        "lines",
        "prompts",
        "outputs/structure",
        "outputs/expression",
        "outputs/methods_stats",
        "outputs/logic_argument",
        "outputs/figure_table",
        "outputs/ethics",
        "outputs/citation",
        "outputs/originality",
        "outputs/final",
        "status",
        "logs",
        "translations",
    ];
    for d in dirs {
        if let Err(e) = fs::create_dir_all(proj_path.join(d)) {
            emit::fail(
                "CREATE_DIR_FAILED",
                &format!("Failed to create subdirectory {}: {}", d, e),
            );
        }
    }

    println!(
        "{}",
        json!({"event": "progress", "task": "init-project", "step": "create_logs", "percent": 40})
    );

    for lf in [
        "preprocess.log",
        "llm_calls.log",
        "citation_db.log",
        "errors.log",
        "merge.log",
    ] {
        if let Err(e) = fs::write(proj_path.join("logs").join(lf), "") {
            emit::fail(
                "CREATE_LOG_FAILED",
                &format!("Failed to create log file {}: {}", lf, e),
            );
        }
    }

    println!(
        "{}",
        json!({"event": "progress", "task": "init-project", "step": "create_json", "percent": 60})
    );

    let ts = jst_now_iso();
    let abs_proj = fs::canonicalize(proj_path).unwrap_or_else(|_| proj_path.to_path_buf());
    let project_id = abs_proj
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();

    let project_json = json!({
        "project_id": project_id,
        "created_at": ts,
        "updated_at": ts,
        "source": {
            "original_docx_path": Value::Null,
            "original_pdf_path": Value::Null,
            "docx_path": Value::Null,
            "pdf_path": Value::Null,
            "docx_sha256": Value::Null,
            "pdf_sha256": Value::Null,
            "docx_size_bytes": Value::Null,
            "pdf_size_bytes": Value::Null,
            "input_validation_status": "not_started",
            "source_mode": "docx_only",
            "line_numbers_available": false,
            "supplemental_files": [],
        },
        "manuscript": {
            "title": Value::Null,
            "language": Value::Null,
            "article_type": Value::Null,
            "journal": Value::Null,
        },
        "preprocess": {
            "status": "not_started",
            "numbering_status": "not_started",
            "sections_status": "not_started",
            "citation_extraction_status": "not_started",
            "docx_pdf_match_ratio": Value::Null,
            "line_extraction_status": "not_started",
            "line_alignment_confidence": Value::Null,
            "location_mode": "paragraph_sentence",
        },
        "settings": {
            "location_display": "both",
            "secure_mode": false,
        },
    });
    if let Err(e) = fs::write(
        &proj_json_path,
        serde_json::to_string_pretty(&project_json).expect("serialize project.json"),
    ) {
        emit::fail("WRITE_PROJECT_JSON_FAILED", &format!("{}", e));
    }

    println!(
        "{}",
        json!({"event": "progress", "task": "init-project", "step": "create_status", "percent": 80})
    );

    let check_default = json!({
        "llm01": "not_started",
        "llm02": "not_started",
        "llm03": "not_started",
        "manual": "not_used",
        "merged": "not_started",
    });
    let task_status = json!({
        "preprocess": "not_started",
        "citation_db": "not_started",
        "summary": "not_started",
        "checks": {
            "structure": check_default,
            "expression": check_default,
            "methods_stats": check_default,
            "logic_argument": check_default,
            "figure_table": check_default,
            "ethics": check_default,
            "citation": check_default,
            "originality": check_default,
        },
        "final_merge": "not_started",
    });
    if let Err(e) = fs::write(
        proj_path.join("status").join("task_status.json"),
        serde_json::to_string_pretty(&task_status).expect("serialize task_status.json"),
    ) {
        emit::fail("WRITE_STATUS_JSON_FAILED", &format!("{}", e));
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "init-project",
            "project": abs_proj.to_string_lossy(),
            "message": "Project folder created successfully.",
        })
    );
}

pub fn cmd_validate_input(docx_path: &str, pdf_path: Option<&str>) {
    println!(
        "{}",
        json!({"event": "progress", "task": "validate-input", "step": "check_files", "percent": 0})
    );

    if let Err(errors) = validate_input_files(docx_path, pdf_path) {
        for e in &errors {
            println!(
                "{}",
                json!({"event": "progress", "task": "validate-input", "step": "error", "message": e})
            );
        }
        emit::fail("INPUT_VALIDATION_FAILED", &errors.join("; "));
    }

    println!(
        "{}",
        json!({"event": "progress", "task": "validate-input", "step": "compute_hash", "percent": 50})
    );

    let docx_abs = fs::canonicalize(docx_path)
        .unwrap_or_else(|_| Path::new(docx_path).to_path_buf());
    let docx_sha = match compute_sha256(&docx_abs) {
        Ok(h) => h,
        Err(e) => emit::fail("HASH_FAILED", &e),
    };
    let docx_size = fs::metadata(&docx_abs).map(|m| m.len()).unwrap_or(0);

    let (pdf_abs_opt, pdf_sha_opt, pdf_size_opt) = match pdf_path {
        Some(p) if !p.is_empty() => {
            let abs = fs::canonicalize(p).unwrap_or_else(|_| Path::new(p).to_path_buf());
            let sha = match compute_sha256(&abs) {
                Ok(h) => h,
                Err(e) => emit::fail("HASH_FAILED", &e),
            };
            let size = fs::metadata(&abs).map(|m| m.len()).unwrap_or(0);
            (
                Some(abs.to_string_lossy().to_string()),
                Some(sha),
                Some(size),
            )
        }
        _ => (None, None, None),
    };

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "validate-input",
            "docx_path": docx_abs.to_string_lossy(),
            "pdf_path": pdf_abs_opt,
            "docx_sha256": docx_sha,
            "pdf_sha256": pdf_sha_opt,
            "docx_size_bytes": docx_size,
            "pdf_size_bytes": pdf_size_opt,
            "message": "Input files are valid.",
        })
    );
}

pub fn cmd_clear_check(project_dir: &str, check_name: &str) {
    if !VALID_CHECKS.contains(&check_name) {
        emit::fail(
            "INVALID_CHECK_NAME",
            &format!(
                "Invalid check name: {}. Available: {}",
                check_name,
                VALID_CHECKS.join(", ")
            ),
        );
    }

    let proj_path = Path::new(project_dir);
    let out_dir = proj_path.join("outputs").join(check_name);
    let mut deleted = 0usize;
    if out_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&out_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() && fs::remove_file(&p).is_ok() {
                    deleted += 1;
                }
            }
        }
    }

    let status_path = proj_path.join("status").join("task_status.json");
    if status_path.is_file() {
        if let Ok(content) = fs::read_to_string(&status_path) {
            if let Ok(mut task_status) = serde_json::from_str::<Value>(&content) {
                if let Some(checks) = task_status
                    .get_mut("checks")
                    .and_then(|c| c.as_object_mut())
                {
                    checks.remove(check_name);
                }
                let _ = fs::write(
                    &status_path,
                    serde_json::to_string_pretty(&task_status).unwrap_or_default(),
                );
            }
        }
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "clear-check",
            "check_name": check_name,
            "deleted_count": deleted,
            "message": format!("Cleared {} file(s) for {}", deleted, check_name),
        })
    );
}

pub fn cmd_delete_section_translation_ja(project_dir: &str, section_id: &str) {
    let proj_path = Path::new(project_dir);
    let translations_path = proj_path
        .join("translations")
        .join("section_translations_ja.json");

    if !translations_path.is_file() {
        println!(
            "{}",
            json!({
                "event": "done",
                "task": "delete-section-translation-ja",
                "section_id": section_id,
                "deleted": false,
                "message": "No translations file found. Nothing to delete.",
            })
        );
        return;
    }

    let content = match fs::read_to_string(&translations_path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read translations: {}", e)),
    };
    let mut data: Value = match serde_json::from_str(&content) {
        Ok(v) => v,
        Err(e) => emit::fail("PARSE_ERROR", &format!("Invalid JSON in translations: {}", e)),
    };

    let removed = data
        .get_mut("sections")
        .and_then(|s| s.as_object_mut())
        .and_then(|m| m.remove(section_id))
        .is_some();

    if !removed {
        println!(
            "{}",
            json!({
                "event": "done",
                "task": "delete-section-translation-ja",
                "section_id": section_id,
                "deleted": false,
                "message": format!("Section '{}' has no translation. Nothing to delete.", section_id),
            })
        );
        return;
    }

    let ts = jst_now_iso();
    if let Some(obj) = data.as_object_mut() {
        obj.insert("updated_at".to_string(), json!(ts));
    }
    if let Err(e) = fs::write(
        &translations_path,
        serde_json::to_string_pretty(&data).unwrap_or_default(),
    ) {
        emit::fail("WRITE_ERROR", &format!("Failed to save translations: {}", e));
    }

    update_project_timestamp(proj_path, &ts);

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "delete-section-translation-ja",
            "section_id": section_id,
            "deleted": true,
            "message": format!("Deleted translation for section '{}'.", section_id),
        })
    );
}

pub fn cmd_delete_all_section_translations_ja(project_dir: &str) {
    let proj_path = Path::new(project_dir);
    let translations_path = proj_path
        .join("translations")
        .join("section_translations_ja.json");

    if !translations_path.is_file() {
        println!(
            "{}",
            json!({
                "event": "done",
                "task": "delete-all-section-translations-ja",
                "deleted_count": 0,
                "message": "No translations file found. Nothing to delete.",
            })
        );
        return;
    }

    let deleted_count = fs::read_to_string(&translations_path)
        .ok()
        .and_then(|c| serde_json::from_str::<Value>(&c).ok())
        .and_then(|v| v.get("sections").and_then(|s| s.as_object()).map(|m| m.len()))
        .unwrap_or(0);

    if let Err(e) = fs::remove_file(&translations_path) {
        emit::fail("DELETE_ERROR", &format!("Failed to remove translations: {}", e));
    }

    update_project_timestamp(proj_path, &jst_now_iso());

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "delete-all-section-translations-ja",
            "deleted_count": deleted_count,
            "message": format!("Deleted all {} section translations.", deleted_count),
        })
    );
}

fn update_project_timestamp(proj_path: &Path, ts: &str) {
    let proj_json = proj_path.join("project.json");
    if proj_json.is_file() {
        if let Ok(content) = fs::read_to_string(&proj_json) {
            if let Ok(mut proj) = serde_json::from_str::<Value>(&content) {
                if let Some(obj) = proj.as_object_mut() {
                    obj.insert("updated_at".to_string(), json!(ts));
                }
                let _ = fs::write(
                    &proj_json,
                    serde_json::to_string_pretty(&proj).unwrap_or_default(),
                );
            }
        }
    }
}

pub fn cmd_attach_source(project_dir: &str, docx_path: &str, pdf_path: Option<&str>) {
    println!(
        "{}",
        json!({"event": "progress", "task": "attach-source", "step": "validate", "percent": 0})
    );

    let proj_path = Path::new(project_dir);
    let proj_json_path = proj_path.join("project.json");
    if !proj_json_path.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }
    if is_under_release(project_dir) {
        emit::fail(
            "RELEASE_FOLDER_REJECTED",
            "Project folder must not be inside a release/ directory.",
        );
    }

    if let Err(errors) = validate_input_files(docx_path, pdf_path) {
        for e in &errors {
            println!(
                "{}",
                json!({"event": "progress", "task": "attach-source", "step": "error", "message": e})
            );
        }
        emit::fail("INPUT_VALIDATION_FAILED", &errors.join("; "));
    }

    let docx_abs = fs::canonicalize(docx_path).unwrap_or_else(|_| Path::new(docx_path).to_path_buf());
    let docx_sha = match compute_sha256(&docx_abs) {
        Ok(h) => h,
        Err(e) => emit::fail("HASH_FAILED", &e),
    };
    let docx_size = fs::metadata(&docx_abs).map(|m| m.len()).unwrap_or(0);

    let pdf_clean = pdf_path.filter(|s| !s.is_empty());
    let (pdf_abs_opt, pdf_sha_opt, pdf_size_opt) = match pdf_clean {
        Some(p) => {
            let abs = fs::canonicalize(p).unwrap_or_else(|_| Path::new(p).to_path_buf());
            let sha = match compute_sha256(&abs) {
                Ok(h) => h,
                Err(e) => emit::fail("HASH_FAILED", &e),
            };
            let size = fs::metadata(&abs).map(|m| m.len()).unwrap_or(0);
            (Some(abs), Some(sha), Some(size))
        }
        None => (None, None, None),
    };

    let source_mode = if pdf_clean.is_some() {
        "docx_with_pdf"
    } else {
        "docx_only"
    };

    let source_dir = proj_path.join("source");
    let _ = fs::create_dir_all(&source_dir);
    let dest_docx = source_dir.join("manuscript.docx");
    let dest_pdf = pdf_clean.map(|_| source_dir.join("manuscript_line_numbered.pdf"));

    let mut existing = Vec::new();
    if dest_docx.exists() {
        existing.push("manuscript.docx");
    }
    if dest_pdf.as_ref().is_some_and(|p| p.exists()) {
        existing.push("manuscript_line_numbered.pdf");
    }
    if !existing.is_empty() {
        emit::fail(
            "SOURCE_EXISTS",
            &format!(
                "source/ already contains: {}. Remove them first or use a different project folder.",
                existing.join(", ")
            ),
        );
    }

    if let Err(e) = fs::copy(&docx_abs, &dest_docx) {
        emit::fail("COPY_FAILED", &format!("Failed to copy docx: {}", e));
    }
    if let (Some(src), Some(dst)) = (pdf_abs_opt.as_ref(), dest_pdf.as_ref()) {
        if let Err(e) = fs::copy(src, dst) {
            emit::fail("COPY_FAILED", &format!("Failed to copy pdf: {}", e));
        }
    }

    let mut proj: Value = match fs::read_to_string(&proj_json_path)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_PROJECT_FAILED", "Failed to read project.json"),
    };

    let ts = jst_now_iso();
    if let Some(obj) = proj.as_object_mut() {
        obj.insert("updated_at".to_string(), json!(ts));
        let src_obj = obj
            .entry("source".to_string())
            .or_insert_with(|| json!({}));
        if let Some(s) = src_obj.as_object_mut() {
            s.insert(
                "original_docx_path".to_string(),
                json!(docx_abs.to_string_lossy()),
            );
            s.insert(
                "original_pdf_path".to_string(),
                pdf_abs_opt
                    .as_ref()
                    .map(|p| json!(p.to_string_lossy()))
                    .unwrap_or(Value::Null),
            );
            s.insert("docx_path".to_string(), json!("source/manuscript.docx"));
            s.insert(
                "pdf_path".to_string(),
                if pdf_clean.is_some() {
                    json!("source/manuscript_line_numbered.pdf")
                } else {
                    Value::Null
                },
            );
            s.insert("docx_sha256".to_string(), json!(docx_sha));
            s.insert("pdf_sha256".to_string(), json!(pdf_sha_opt));
            s.insert("docx_size_bytes".to_string(), json!(docx_size));
            s.insert("pdf_size_bytes".to_string(), json!(pdf_size_opt));
            s.insert("input_validation_status".to_string(), json!("ok"));
            s.insert("source_mode".to_string(), json!(source_mode));
            s.insert("line_numbers_available".to_string(), json!(false));
        }
    }

    if let Err(e) = fs::write(
        &proj_json_path,
        serde_json::to_string_pretty(&proj).unwrap_or_default(),
    ) {
        emit::fail("WRITE_PROJECT_FAILED", &format!("{}", e));
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "attach-source",
            "docx_path": "source/manuscript.docx",
            "pdf_path": if pdf_clean.is_some() { Some("source/manuscript_line_numbered.pdf") } else { None },
            "docx_sha256": docx_sha,
            "pdf_sha256": pdf_sha_opt,
            "source_mode": source_mode,
            "line_numbers_available": false,
            "message": "Source files attached successfully.",
        })
    );
}

pub fn cmd_attach_supplemental(project_dir: &str, file_paths: &[String]) {
    let proj_path = Path::new(project_dir);
    let proj_json_path = proj_path.join("project.json");
    if !proj_json_path.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }
    if is_under_release(project_dir) {
        emit::fail(
            "RELEASE_FOLDER_REJECTED",
            "Project folder must not be inside a release/ directory.",
        );
    }

    let supp_dir = proj_path.join("source").join("supplemental");
    let _ = fs::create_dir_all(&supp_dir);

    let mut proj: Value = match fs::read_to_string(&proj_json_path)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_PROJECT_FAILED", "Failed to read project.json"),
    };

    let mut existing: Vec<Value> = proj
        .get("source")
        .and_then(|s| s.get("supplemental_files"))
        .and_then(|a| a.as_array())
        .cloned()
        .unwrap_or_default();
    let mut existing_names: std::collections::HashSet<String> = existing
        .iter()
        .filter_map(|e| e.get("stored_path").and_then(|v| v.as_str()).map(String::from))
        .collect();

    let mut new_entries = Vec::new();
    for fp in file_paths {
        let src = Path::new(fp);
        if !src.is_file() {
            emit::fail("FILE_NOT_FOUND", &format!("Supplemental file not found: {}", fp));
        }
        let orig_fname = src
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "file".to_string());
        let stem = src
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| orig_fname.clone());
        let ext = src
            .extension()
            .map(|s| format!(".{}", s.to_string_lossy()))
            .unwrap_or_default();

        let mut fname = orig_fname.clone();
        let mut dest = supp_dir.join(&fname);
        let mut counter = 1usize;
        while dest.exists() || existing_names.contains(&format!("source/supplemental/{}", fname)) {
            fname = format!("{}_{}{}", stem, counter, ext);
            dest = supp_dir.join(&fname);
            counter += 1;
        }

        if let Err(e) = fs::copy(src, &dest) {
            emit::fail("COPY_FAILED", &format!("Failed to copy {}: {}", fp, e));
        }
        let abs = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
        let sha = match compute_sha256(&abs) {
            Ok(h) => h,
            Err(e) => emit::fail("HASH_FAILED", &e),
        };
        let size = fs::metadata(&abs).map(|m| m.len()).unwrap_or(0);
        let stored_path = format!("source/supplemental/{}", fname);
        existing_names.insert(stored_path.clone());
        new_entries.push(json!({
            "original_path": abs.to_string_lossy(),
            "stored_path": stored_path,
            "filename": fname,
            "size_bytes": size,
            "sha256": sha,
        }));
    }

    let stored_list: Vec<String> = new_entries
        .iter()
        .filter_map(|e| e.get("stored_path").and_then(|v| v.as_str()).map(String::from))
        .collect();
    let count = new_entries.len();
    existing.extend(new_entries);

    let ts = jst_now_iso();
    if let Some(obj) = proj.as_object_mut() {
        obj.insert("updated_at".to_string(), json!(ts));
        let src_obj = obj.entry("source".to_string()).or_insert_with(|| json!({}));
        if let Some(s) = src_obj.as_object_mut() {
            s.insert("supplemental_files".to_string(), json!(existing));
        }
    }
    if let Err(e) = fs::write(
        &proj_json_path,
        serde_json::to_string_pretty(&proj).unwrap_or_default(),
    ) {
        emit::fail("WRITE_PROJECT_FAILED", &format!("{}", e));
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "attach-supplemental",
            "count": count,
            "files": stored_list,
            "message": format!("{} supplemental file(s) attached.", count),
        })
    );
}

fn category_label(check: &str) -> &'static str {
    match check {
        "structure" => "Structure",
        "expression" => "Expression",
        "methods_stats" => "Methods and Statistics",
        "logic_argument" => "Logic and Argument",
        "figure_table" => "Figures and Tables",
        "ethics" => "Ethics and Conflict of Interest",
        _ => "",
    }
}

fn severity_rank(s: &str) -> u8 {
    match s {
        "major" => 0,
        "minor" => 1,
        _ => 2,
    }
}

fn confidence_rank(s: &str) -> u8 {
    match s {
        "high" => 0,
        "medium" => 1,
        "low" => 2,
        _ => 3,
    }
}

pub fn cmd_move_finding(
    project_dir: &str,
    source_check: &str,
    dest_check: &str,
    finding_id: &str,
) {
    if !VALID_CHECKS.contains(&source_check) {
        emit::fail(
            "INVALID_SOURCE_CHECK",
            &format!("Source check '{}' is not valid.", source_check),
        );
    }
    if !VALID_CHECKS.contains(&dest_check) {
        emit::fail(
            "INVALID_DEST_CHECK",
            &format!("Destination check '{}' is not valid.", dest_check),
        );
    }
    if source_check == dest_check {
        emit::fail("SAME_CHECK", "Source and destination checks must be different.");
    }

    let proj_path = Path::new(project_dir);
    let out_dir = proj_path.join("outputs");
    let src_path = out_dir.join(source_check).join("merged.section.json");
    let dst_path = out_dir.join(dest_check).join("merged.section.json");

    if !src_path.is_file() {
        emit::fail(
            "NO_SOURCE_MERGED",
            &format!(
                "merged.section.json not found for {}. Run merge-section first.",
                source_check
            ),
        );
    }
    if !dst_path.is_file() {
        emit::fail(
            "NO_DEST_MERGED",
            &format!(
                "merged.section.json not found for {}. Run merge-section first.",
                dest_check
            ),
        );
    }

    let mut src_data: Value = match fs::read_to_string(&src_path)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to parse source merged.section.json"),
    };
    let mut dst_data: Value = match fs::read_to_string(&dst_path)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
    {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to parse destination merged.section.json"),
    };

    let src_comments = src_data
        .get("comments")
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default();
    let mut moved: Option<Value> = None;
    let mut new_src_comments = Vec::new();
    for c in src_comments {
        if c.get("comment_id").and_then(|v| v.as_str()) == Some(finding_id) {
            moved = Some(c);
        } else {
            new_src_comments.push(c);
        }
    }
    let mut moved_comment = match moved {
        Some(m) => m,
        None => emit::fail(
            "FINDING_NOT_FOUND",
            &format!(
                "Finding with comment_id '{}' not found in {}/merged.section.json",
                finding_id, source_check
            ),
        ),
    };

    let label = category_label(dest_check);
    if !label.is_empty() {
        if let Some(obj) = moved_comment.as_object_mut() {
            obj.insert("category".to_string(), json!(label));
        }
    }
    // Temporary sentinel key to identify moved item after sort
    if let Some(obj) = moved_comment.as_object_mut() {
        obj.insert("__pra_moved_marker".to_string(), json!(true));
    }

    let mut dst_comments = dst_data
        .get("comments")
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default();
    dst_comments.push(moved_comment);

    let sort_fn = |a: &Value, b: &Value| {
        let ka = (
            severity_rank(a.get("severity").and_then(|v| v.as_str()).unwrap_or("minor")),
            confidence_rank(a.get("confidence").and_then(|v| v.as_str()).unwrap_or("low")),
        );
        let kb = (
            severity_rank(b.get("severity").and_then(|v| v.as_str()).unwrap_or("minor")),
            confidence_rank(b.get("confidence").and_then(|v| v.as_str()).unwrap_or("low")),
        );
        ka.cmp(&kb)
    };
    new_src_comments.sort_by(sort_fn);
    dst_comments.sort_by(sort_fn);

    for (i, c) in new_src_comments.iter_mut().enumerate() {
        if let Some(obj) = c.as_object_mut() {
            obj.insert("comment_id".to_string(), json!(format!("{}_{:03}", source_check, i + 1)));
        }
    }
    let mut new_finding_id = String::new();
    for (i, c) in dst_comments.iter_mut().enumerate() {
        let cid = format!("{}_{:03}", dest_check, i + 1);
        if let Some(obj) = c.as_object_mut() {
            if obj.remove("__pra_moved_marker").is_some() {
                new_finding_id = cid.clone();
            }
            obj.insert("comment_id".to_string(), json!(cid));
        }
    }

    let ts = jst_now_iso();
    if let Some(obj) = src_data.as_object_mut() {
        obj.insert("comments".to_string(), json!(new_src_comments));
        obj.insert("generated_at".to_string(), json!(ts));
    }
    if let Some(obj) = dst_data.as_object_mut() {
        obj.insert("comments".to_string(), json!(dst_comments));
        obj.insert("generated_at".to_string(), json!(ts));
    }

    if let Err(e) = fs::write(&src_path, serde_json::to_string_pretty(&src_data).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to write source JSON: {}", e));
    }
    if let Err(e) = fs::write(&dst_path, serde_json::to_string_pretty(&dst_data).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to write dest JSON: {}", e));
    }

    for (check, data) in [(source_check, &src_data), (dest_check, &dst_data)] {
        if let Ok(parsed) = serde_json::from_value::<crate::merge::MergedOutput>(data.clone()) {
            let md = crate::merge::build_markdown(&parsed);
            let _ = fs::write(out_dir.join(check).join("merged.section.md"), md);
        }
    }

    update_project_timestamp(proj_path, &ts);

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "move-finding",
            "source": source_check,
            "dest": dest_check,
            "old_id": finding_id,
            "new_id": new_finding_id,
            "message": format!("Moved {} from {} to {} (new id: {}).", finding_id, source_check, dest_check, new_finding_id),
        })
    );
}

pub fn cmd_citation_open_log(project_dir: &str, log_name: &str) {
    let log_path = Path::new(project_dir)
        .join("logs")
        .join(format!("{}.log", log_name));
    if !log_path.is_file() {
        emit::fail(
            "NO_LOG_FILE",
            &format!("Log file not found: {}", log_path.to_string_lossy()),
        );
    }
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/c", "start", "", &log_path.to_string_lossy()])
            .status();
        if let Err(e) = status {
            emit::fail("OPEN_LOG_FAILED", &format!("Failed to open log file: {}", e));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(&log_path).status();
    }
    println!(
        "{}",
        json!({
            "event": "done",
            "task": "citation-open-log",
            "path": log_path.to_string_lossy(),
            "message": format!("Opened {}", log_path.to_string_lossy()),
        })
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_is_under_release() {
        assert!(is_under_release("C:/foo/release/proj"));
        assert!(is_under_release("/home/user/Release/bar"));
        assert!(!is_under_release("C:/foo/my_project"));
    }

    #[test]
    fn test_compute_sha256_known_value() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("hello.txt");
        fs::write(&p, b"hello").unwrap();
        let hash = compute_sha256(&p).unwrap();
        assert_eq!(
            hash,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    #[test]
    fn test_validate_input_files_ok_and_errors() {
        let dir = tempdir().unwrap();
        let docx = dir.path().join("paper.docx");
        let pdf = dir.path().join("paper.pdf");
        fs::write(&docx, b"dummy docx").unwrap();
        fs::write(&pdf, b"dummy pdf").unwrap();
        assert!(validate_input_files(docx.to_str().unwrap(), Some(pdf.to_str().unwrap())).is_ok());

        let empty = dir.path().join("empty.docx");
        fs::write(&empty, b"").unwrap();
        let errs = validate_input_files(empty.to_str().unwrap(), None).unwrap_err();
        assert!(errs.iter().any(|e| e.contains("empty")));
    }

    #[test]
    fn test_init_and_clear_check() {
        let dir = tempdir().unwrap();
        let proj = dir.path().join("test_proj");
        cmd_init_project(proj.to_str().unwrap());
        assert!(proj.join("project.json").is_file());
        assert!(proj.join("status/task_status.json").is_file());
        assert!(proj.join("logs/preprocess.log").is_file());

        let dummy_out = proj.join("outputs/structure/raw.json");
        fs::write(&dummy_out, "{}").unwrap();
        cmd_clear_check(proj.to_str().unwrap(), "structure");
        assert!(!dummy_out.exists());

        let status: Value =
            serde_json::from_str(&fs::read_to_string(proj.join("status/task_status.json")).unwrap())
                .unwrap();
        assert!(status["checks"].get("structure").is_none());
    }

    #[test]
    fn test_delete_section_translations() {
        let dir = tempdir().unwrap();
        let proj = dir.path().join("t_proj");
        cmd_init_project(proj.to_str().unwrap());
        let t_path = proj.join("translations/section_translations_ja.json");
        fs::write(
            &t_path,
            serde_json::to_string_pretty(&json!({
                "sections": { "intro": { "text": "a" }, "methods": { "text": "b" } }
            }))
            .unwrap(),
        )
        .unwrap();

        cmd_delete_section_translation_ja(proj.to_str().unwrap(), "intro");
        let after: Value = serde_json::from_str(&fs::read_to_string(&t_path).unwrap()).unwrap();
        assert!(after["sections"].get("intro").is_none());
        assert!(after["sections"].get("methods").is_some());

        cmd_delete_all_section_translations_ja(proj.to_str().unwrap());
        assert!(!t_path.exists());
    }

    #[test]
    fn test_attach_source_and_supplemental() {
        let dir = tempdir().unwrap();
        let proj = dir.path().join("a_proj");
        cmd_init_project(proj.to_str().unwrap());

        let docx = dir.path().join("ms.docx");
        let supp = dir.path().join("fig1.png");
        fs::write(&docx, b"docx content").unwrap();
        fs::write(&supp, b"png bytes").unwrap();

        cmd_attach_source(proj.to_str().unwrap(), docx.to_str().unwrap(), None);
        assert!(proj.join("source/manuscript.docx").is_file());

        cmd_attach_supplemental(
            proj.to_str().unwrap(),
            &[supp.to_str().unwrap().to_string()],
        );
        assert!(proj.join("source/supplemental/fig1.png").is_file());

        let meta: Value =
            serde_json::from_str(&fs::read_to_string(proj.join("project.json")).unwrap()).unwrap();
        assert_eq!(meta["source"]["source_mode"], "docx_only");
        assert_eq!(meta["source"]["supplemental_files"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn test_move_finding_between_checks() {
        let dir = tempdir().unwrap();
        let proj = dir.path().join("m_proj");
        cmd_init_project(proj.to_str().unwrap());

        let src_json = proj.join("outputs/structure/merged.section.json");
        let dst_json = proj.join("outputs/expression/merged.section.json");
        fs::write(
            &src_json,
            serde_json::to_string_pretty(&json!({
                "check_name": "structure",
                "comments": [
                    {"comment_id": "structure_001", "severity": "major", "confidence": "high", "category": "Structure", "issue": "one"},
                    {"comment_id": "structure_002", "severity": "minor", "confidence": "low", "category": "Structure", "issue": "two"}
                ]
            })).unwrap(),
        ).unwrap();
        fs::write(
            &dst_json,
            serde_json::to_string_pretty(&json!({
                "check_name": "expression",
                "comments": [
                    {"comment_id": "expression_001", "severity": "minor", "confidence": "medium", "category": "Expression", "issue": "existing"}
                ]
            })).unwrap(),
        ).unwrap();

        cmd_move_finding(proj.to_str().unwrap(), "structure", "expression", "structure_001");

        let src_after: Value = serde_json::from_str(&fs::read_to_string(&src_json).unwrap()).unwrap();
        let dst_after: Value = serde_json::from_str(&fs::read_to_string(&dst_json).unwrap()).unwrap();
        assert_eq!(src_after["comments"].as_array().unwrap().len(), 1);
        assert_eq!(src_after["comments"][0]["comment_id"], "structure_001");
        assert_eq!(src_after["comments"][0]["issue"], "two");
        assert_eq!(dst_after["comments"].as_array().unwrap().len(), 2);
        // major/high sorts before minor/medium
        assert_eq!(dst_after["comments"][0]["issue"], "one");
        assert_eq!(dst_after["comments"][0]["comment_id"], "expression_001");
        assert_eq!(dst_after["comments"][0]["category"], "Expression");
    }
}
