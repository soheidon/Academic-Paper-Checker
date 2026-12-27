//! LLM translation and result-editing commands:
//! - `translate-check-result`
//! - `translate-external-check`
//! - `translate-card-ja`
//! - `translate-result-content`
//! - `edit-result-content`

use std::fs;
use std::path::Path;

use chrono::{FixedOffset, Utc};
use regex::Regex;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

const VALID_CHECKS: &[&str] = &[
    "structure",
    "expression",
    "methods_stats",
    "logic_argument",
    "figure_table",
    "ethics",
];

const TRANSLATION_SYSTEM_PROMPT: &str = "あなたは医学・心理学・社会科学分野の学術論文を正確に読むための翻訳支援AIです。\n\
以下の英語本文を、日本語で正確に翻訳してください。\n\n\
要件：\n\
- 原文の意味を変えない\n\
- 学術的な正確さを保ちつつ、自然な日本語に翻訳してください\n\
- 統計用語、尺度名、固有名詞、引用表記は保持する\n\
- 見出し構造を保持する\n\
- 省略しない\n\
- 原文にない解釈や評価を加えない\n\
- 出力は日本語訳のみ";

fn sha256_hex(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{:02x}", b));
    }
    hex
}

fn save_section_translations(
    translations_dir: &Path,
    sections_map: &Map<String, Value>,
    project_dir: &Path,
) -> Result<(), String> {
    fs::create_dir_all(translations_dir)
        .map_err(|e| format!("Failed to create translations dir: {}", e))?;
    let now = jst_now_iso();
    let output = json!({
        "sections": Value::Object(sections_map.clone()),
        "generated_at": now,
    });
    let out_path = translations_dir.join("section_translations_ja.json");
    fs::write(&out_path, serde_json::to_string_pretty(&output).unwrap_or_default())
        .map_err(|e| format!("Failed to write {}: {}", out_path.display(), e))?;
    let proj_path = project_dir.join("project.json");
    if let Some(mut proj) = read_json_optional(&proj_path) {
        if let Some(obj) = proj.as_object_mut() {
            obj.insert("updated_at".to_string(), json!(now));
        }
        fs::write(&proj_path, serde_json::to_string_pretty(&proj).unwrap_or_default())
            .map_err(|e| format!("Failed to update project.json: {}", e))?;
    }
    Ok(())
}

use crate::emit;
use crate::json_repair::parse_llm_json;
use crate::llm_client::{chat_completion, resolve_llm_api_key, LlmProvider};
use crate::llm_prompts::truncate_chars;

fn jst_now_iso() -> String {
    let offset = FixedOffset::east_opt(9 * 3600).unwrap();
    Utc::now().with_timezone(&offset).to_rfc3339()
}

fn read_json_optional(path: &Path) -> Option<Value> {
    if !path.is_file() {
        return None;
    }
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn translate_single_ja(prov: &LlmProvider, text: &str, temperature: f64) -> Option<String> {
    let msgs = vec![
        json!({
            "role": "system",
            "content": "Translate the following English text to Japanese. Respond in JSON format."
        }),
        json!({
            "role": "user",
            "content": format!("Translate to Japanese:\n\n{}\n\nJSON: {{\"translation\": \"Japanese translation here\"}}", text)
        }),
    ];
    let res = chat_completion(prov, &msgs, 2048, Some(temperature), 60, false);
    if !res.ok {
        return None;
    }
    let parsed = parse_llm_json(res.content.as_deref().unwrap_or(""))?;
    parsed
        .get("translation")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// Extract the English section from bilingual `JA --- EN` markdown.
pub fn extract_en_section_for_translation(source_text: &str) -> String {
    let normalized = source_text.replace("\r\n", "\n");
    if let Some(pos) = normalized.find("\n\n---\n\n") {
        let after = normalized[pos + 7..].trim();
        let re = Regex::new(r"^#[^\n]*\n+").unwrap();
        re.replace(after, "").to_string()
    } else {
        source_text.to_string()
    }
}

/// `translate-check-result`: Translate a check result (summary + findings) from EN to JA.
#[allow(clippy::too_many_arguments)]
pub fn cmd_translate_check_result(
    project_dir: &str,
    check_name: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
) {
    println!(
        "{}",
        json!({
            "event": "progress",
            "task": "translate-check",
            "step": "validate",
            "percent": 0,
            "check": check_name,
            "slot": slot,
        })
    );
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("NO_API_KEY", "No API key provided for translation.");
    };
    if !VALID_CHECKS.contains(&check_name) {
        emit::fail(
            "INVALID_CHECK",
            &format!(
                "Invalid check '{}'. Expected one of: {}",
                check_name,
                VALID_CHECKS.join(", ")
            ),
        );
    }

    let proj_path = Path::new(project_dir);
    let src_path = if slot == "merged" {
        proj_path
            .join("outputs")
            .join(check_name)
            .join("merged.section.json")
    } else {
        proj_path
            .join("outputs")
            .join(check_name)
            .join(format!("{}.raw.json", slot))
    };
    if !src_path.is_file() {
        emit::fail(
            "NO_CHECK_RESULT",
            &format!("Check result not found: {}. Run the check first.", src_path.display()),
        );
    }
    let Some(result) = read_json_optional(&src_path) else {
        emit::fail("READ_ERROR", "Failed to read or parse check result JSON.");
    };

    let summary = result
        .get("summary")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let mut findings: Vec<(String, String)> = Vec::new();
    let arr_key = if slot == "merged" { "comments" } else { "findings" };
    let id_key = if slot == "merged" { "comment_id" } else { "finding_id" };
    if let Some(arr) = result.get(arr_key).and_then(|v| v.as_array()) {
        for fi in arr {
            let fid = fi
                .get(id_key)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let issue = fi
                .get("issue")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            findings.push((fid, issue));
        }
    }

    let item_count = usize::from(!summary.trim().is_empty()) + findings.len();
    if item_count == 0 {
        println!(
            "{}",
            json!({
                "event": "done",
                "task": "translate-check",
                "check": check_name,
                "slot": slot,
                "translated": false,
                "message": "Nothing to translate.",
            })
        );
        return;
    }

    println!(
        "{}",
        json!({
            "event": "progress",
            "task": "translate-check",
            "step": "calling_llm",
            "percent": 50,
            "check": check_name,
            "slot": slot,
            "item_count": item_count,
        })
    );

    let system_prompt = "You are a professional academic translator. \
Translate the following manuscript check content from English to Japanese. \
Use formal academic Japanese appropriate for scholarly communication. \
Preserve technical terms accurately. \
Respond ONLY with a JSON object in this exact format:\n\
{\"translated\":[{\"kind\":\"summary\",\"text_ja\":\"...\"},\
{\"kind\":\"finding\",\"finding_id\":\"...\",\"issue_ja\":\"...\"}]}";

    let mut user_msg = "Translate these peer review items to Japanese:\n\n".to_string();
    if !summary.trim().is_empty() {
        user_msg.push_str(&format!("[SUMMARY]\n{}\n\n", summary));
    }
    for (fid, issue) in &findings {
        user_msg.push_str(&format!("[FINDING {}]\nISSUE: {}\n\n", fid, issue));
    }

    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let msgs = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": user_msg}),
    ];
    let res = chat_completion(&prov, &msgs, 16_384, Some(0.0), 300, false);
    if !res.ok {
        emit::fail(
            "LLM_CONNECTION_FAILED",
            &format!(
                "Translation LLM call failed: {}",
                res.error.as_deref().unwrap_or("Unknown error")
            ),
        );
    }

    println!(
        "{}",
        json!({
            "event": "progress",
            "task": "translate-check",
            "step": "parsing",
            "percent": 80,
            "check": check_name,
            "slot": slot,
        })
    );

    let Some(parsed) = parse_llm_json(res.content.as_deref().unwrap_or("")) else {
        emit::fail("LLM_INVALID_JSON", "Failed to parse translation response as JSON.");
    };

    let mut summary_ja = String::new();
    let mut findings_ja: Vec<Value> = Vec::new();
    if let Some(arr) = parsed.get("translated").and_then(|v| v.as_array()) {
        for ti in arr {
            match ti.get("kind").and_then(|v| v.as_str()) {
                Some("summary") => {
                    summary_ja = ti
                        .get("text_ja")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                }
                Some("finding") => {
                    findings_ja.push(json!({
                        "finding_id": ti.get("finding_id").and_then(|v| v.as_str()).unwrap_or(""),
                        "issue_ja": ti.get("issue_ja").and_then(|v| v.as_str()).unwrap_or(""),
                    }));
                }
                _ => {}
            }
        }
    }

    let output = json!({
        "check_name": check_name,
        "source": slot,
        "translated_at": jst_now_iso(),
        "model": res.model,
        "summary_ja": summary_ja,
        "findings_ja": findings_ja,
    });
    let out_dir = proj_path.join("outputs").join(check_name);
    if let Err(e) = fs::create_dir_all(&out_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create output dir: {}", e));
    }
    let out_path = out_dir.join(format!("{}.translation.json", slot));
    if let Err(e) = fs::write(&out_path, serde_json::to_string_pretty(&output).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", out_path.display(), e));
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "translate-check",
            "check": check_name,
            "slot": slot,
            "model": res.model,
            "translated_count": findings_ja.len(),
            "latency_ms": res.latency_ms,
            "message": format!("Translation complete ({} findings translated).", findings_ja.len()),
        })
    );
}

/// `translate-external-check`: Translate external_check.json reasoning fields to Japanese.
#[allow(clippy::too_many_arguments)]
pub fn cmd_translate_external_check(
    project_dir: &str,
    check_name: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    temperature: f64,
) {
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("MISSING_API_KEY", "No API key provided (use --api-key or --api-key-env).");
    };
    let ec_path = Path::new(project_dir)
        .join("outputs")
        .join(check_name)
        .join("external_check.json");
    if !ec_path.is_file() {
        emit::fail("NO_EXTERNAL_CHECK", "No external check found.");
    }
    let Some(mut ec_data) = read_json_optional(&ec_path) else {
        emit::fail("READ_ERROR", "Failed to read or parse external_check.json");
    };

    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let mut translated = 0usize;
    if let Some(verdicts) = ec_data.get_mut("verdicts").and_then(|v| v.as_array_mut()) {
        for v in verdicts.iter_mut() {
            let reasoning = v
                .get("reasoning")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let has_ja = v
                .get("reasoning_ja")
                .and_then(|x| x.as_str())
                .is_some_and(|s| !s.is_empty());
            if reasoning.is_empty() || has_ja {
                continue;
            }
            if let Some(ja) = translate_single_ja(&prov, &reasoning, temperature) {
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("reasoning_ja".to_string(), json!(ja));
                    translated += 1;
                }
            }
        }
    }
    if translated > 0 {
        if let Err(e) = fs::write(&ec_path, serde_json::to_string_pretty(&ec_data).unwrap_or_default()) {
            emit::fail("WRITE_ERROR", &format!("Failed to write external_check.json: {}", e));
        }
    }
    println!(
        "{}",
        json!({
            "event": "done",
            "task": "translate-external-check",
            "check": check_name,
            "translated": translated,
            "message": format!("Translated {} reasoning(s) to Japanese.", translated),
        })
    );
}

/// `translate-card-ja`: Translate untranslated external_check + reevaluation fields to Japanese.
#[allow(clippy::too_many_arguments)]
pub fn cmd_translate_card_ja(
    project_dir: &str,
    check_name: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    temperature: f64,
) {
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("MISSING_API_KEY", "No API key provided.");
    };
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let check_dir = Path::new(project_dir).join("outputs").join(check_name);
    let mut total = 0usize;

    let ec_path = check_dir.join("external_check.json");
    if let Some(mut ec_data) = read_json_optional(&ec_path) {
        let mut changed = false;
        if let Some(verdicts) = ec_data.get_mut("verdicts").and_then(|v| v.as_array_mut()) {
            for v in verdicts.iter_mut() {
                let reasoning = v.get("reasoning").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
                let has_ja = v.get("reasoning_ja").and_then(|x| x.as_str()).is_some_and(|s| !s.is_empty());
                if !reasoning.is_empty() && !has_ja {
                    if let Some(ja) = translate_single_ja(&prov, &reasoning, temperature) {
                        if let Some(obj) = v.as_object_mut() {
                            obj.insert("reasoning_ja".to_string(), json!(ja));
                            changed = true;
                            total += 1;
                        }
                    }
                }
            }
        }
        if changed {
            if let Err(e) = fs::write(&ec_path, serde_json::to_string_pretty(&ec_data).unwrap_or_default()) {
                emit::fail("WRITE_ERROR", &format!("Failed to write external_check.json: {}", e));
            }
        }
    }

    let re_path = check_dir.join("reevaluation.json");
    if let Some(mut re_data) = read_json_optional(&re_path) {
        let mut changed = false;
        if let Some(verdicts) = re_data.get_mut("verdicts").and_then(|v| v.as_array_mut()) {
            for v in verdicts.iter_mut() {
                for (src_k, dst_k) in [
                    ("reasoning", "reasoning_ja"),
                    ("author_comment", "author_comment_ja"),
                ] {
                    let src = v.get(src_k).and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
                    let has_ja = v.get(dst_k).and_then(|x| x.as_str()).is_some_and(|s| !s.is_empty());
                    if !src.is_empty() && !has_ja {
                        if let Some(ja) = translate_single_ja(&prov, &src, temperature) {
                            if let Some(obj) = v.as_object_mut() {
                                obj.insert(dst_k.to_string(), json!(ja));
                                changed = true;
                                total += 1;
                            }
                        }
                    }
                }
            }
        }
        if changed {
            if let Err(e) = fs::write(&re_path, serde_json::to_string_pretty(&re_data).unwrap_or_default()) {
                emit::fail("WRITE_ERROR", &format!("Failed to write reevaluation.json: {}", e));
            }
        }
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "translate-card-ja",
            "check": check_name,
            "translated": total,
            "message": format!("Translated {} untranslated reasoning(s) to Japanese.", total),
        })
    );
}

/// `translate-result-content`: Translate a final result markdown file from EN to JA.
#[allow(clippy::too_many_arguments)]
pub fn cmd_translate_result_content(
    project_dir: &str,
    content_kind: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
) {
    let task_id = "translate-result-content";
    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "kind": content_kind, "slot": slot})
    );
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("NO_API_KEY", "No API key provided for translation.");
    };

    let (src_file, default_ja_h, default_en_h) = match content_kind {
        "overall_assessment" => ("overall_assessment.md", "# 全体所感", "# General Impressions"),
        "verdict" => ("Review_comments.md", "# 投稿準備状況", "# Submission Readiness"),
        "comments_to_authors" => ("comments_to_authors.md", "# 修正提案", "# Fix Suggestions"),
        _ => emit::fail("INVALID_KIND", &format!("Unknown content kind: {}", content_kind)),
    };

    let src_path = Path::new(project_dir)
        .join("outputs")
        .join("final")
        .join("_data")
        .join(src_file);
    if !src_path.is_file() {
        emit::fail(
            "NO_CONTENT",
            &format!("Result file not found: {}. Generate the file first.", src_path.display()),
        );
    }

    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "read_source", "percent": 20, "kind": content_kind})
    );
    let source_text = match fs::read_to_string(&src_path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read {}: {}", src_path.display(), e)),
    };
    let en_text = extract_en_section_for_translation(&source_text);
    if en_text.trim().is_empty() {
        println!(
            "{}",
            json!({
                "event": "done",
                "task": task_id,
                "kind": content_kind,
                "translated": false,
                "message": "No English content to translate.",
            })
        );
        return;
    }

    println!(
        "{}",
        json!({
            "event": "progress",
            "task": task_id,
            "step": "calling_llm",
            "percent": 50,
            "kind": content_kind,
            "slot": slot,
            "text_length": en_text.chars().count(),
        })
    );

    let system_prompt = "You are a professional academic translator specializing in medicine, psychology, \
and social sciences. Translate the following content from English to Japanese. \
Use formal academic Japanese appropriate for scholarly contexts. \
Preserve technical terms accurately (e.g., RCT → RCT, GEE → GEE). \
Translate ALL text including section headers to Japanese. \
Preserve Markdown formatting (##, **, -, etc.) but translate the header text. \
For example, '## Verdict' should become '## 判定', \
'## Reasoning' should become '## 理由', \
'## Key Strengths' should become '## 主な強み', \
'## Key Concerns' should become '## 主な懸念'. \
Output ONLY the translated text, with no additional commentary.";

    let mut user_msg = format!("Translate the following content to Japanese:\n\n{}", en_text);
    if user_msg.chars().count() > 60_000 {
        user_msg = format!(
            "{}\n\n[Content truncated for translation]",
            truncate_chars(&user_msg, 60_000)
        );
    }

    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let msgs = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": user_msg}),
    ];
    let res = chat_completion(&prov, &msgs, 16_384, Some(0.0), 300, false);
    if !res.ok {
        emit::fail(
            "LLM_CONNECTION_FAILED",
            &format!(
                "Translation LLM call failed: {}",
                res.error.as_deref().unwrap_or("Unknown error")
            ),
        );
    }
    let translated_text = res.content.as_deref().unwrap_or("").trim().to_string();

    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "save", "percent": 80, "kind": content_kind})
    );

    let en_header_re = Regex::new(r"\n\n---\n\n(#.*)").unwrap();
    let en_header = en_header_re
        .captures(&source_text.replace("\r\n", "\n"))
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .unwrap_or_else(|| default_en_h.to_string());
    let new_content = format!(
        "{}\n\n{}\n\n---\n\n{}\n\n{}\n",
        default_ja_h, translated_text, en_header, en_text
    );
    if let Err(e) = fs::write(&src_path, new_content) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", src_path.display(), e));
    }

    let tlen = translated_text.chars().count();
    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "kind": content_kind,
            "slot": slot,
            "model": res.model,
            "translated_length": tlen,
            "message": format!("Translated {} to Japanese ({} chars).", content_kind, tlen),
        })
    );
}

/// `edit-result-content`: Apply user instructions to edit overall_assessment.md.
#[allow(clippy::too_many_arguments)]
pub fn cmd_edit_result_content(
    project_dir: &str,
    instruction: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
) {
    let task_id = "edit-result-content";
    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot})
    );
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("NO_API_KEY", "No API key provided.");
    };

    let src_path = Path::new(project_dir)
        .join("outputs")
        .join("final")
        .join("_data")
        .join("overall_assessment.md");
    if !src_path.is_file() {
        emit::fail("NO_CONTENT", "overall_assessment.md not found. Generate it first.");
    }
    let current_text = match fs::read_to_string(&src_path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read overall_assessment.md: {}", e)),
    };

    println!(
        "{}",
        json!({
            "event": "progress",
            "task": task_id,
            "step": "calling_llm",
            "percent": 40,
            "slot": slot,
            "instruction_length": instruction.chars().count(),
        })
    );

    let system_prompt = "You are a submission readiness checker. You are given a manuscript assessment \
and a user instruction. Apply the instruction to modify the assessment text. \
You must ONLY work with the existing text — do NOT introduce new facts, \
references, data, or information from outside the provided text. \
You may adjust wording, tone, emphasis, structure, and phrasing. \
Preserve the overall Markdown structure (headers, sections). \
The assessment has two parts separated by '\\n\\n---\\n\\n': \
the first part is the Japanese version (# 全体所感), \
the second part is the English version (# General Impressions). \
Apply the user's instruction to BOTH language versions consistently. \
Output the COMPLETE modified assessment including both Japanese and English sections, \
with the same '\\n\\n---\\n\\n' separator between them. \
Output ONLY the final text, no commentary.";

    let mut user_msg = format!(
        "## Current assessment:\n\n{}\n\n## Instruction:\n\n{}\n\n\
Apply the instruction above to modify the assessment. \
Return the complete modified assessment with both Japanese and English sections.",
        current_text, instruction
    );
    if user_msg.chars().count() > 50_000 {
        user_msg = format!("{}\n\n[Content truncated]", truncate_chars(&user_msg, 50_000));
    }

    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let msgs = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": user_msg}),
    ];
    let res = chat_completion(&prov, &msgs, 16_384, Some(0.3), 300, false);
    if !res.ok {
        emit::fail(
            "LLM_CONNECTION_FAILED",
            &format!(
                "Edit LLM call failed: {}",
                res.error.as_deref().unwrap_or("Unknown error")
            ),
        );
    }
    let edited = res.content.as_deref().unwrap_or("").trim().to_string();
    if edited.is_empty() {
        emit::fail("EMPTY_RESULT", "LLM returned empty content.");
    }
    if let Err(e) = fs::write(&src_path, &edited) {
        emit::fail("WRITE_ERROR", &format!("Failed to write overall_assessment.md: {}", e));
    }

    let elen = edited.chars().count();
    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "model": res.model,
            "edited_length": elen,
            "message": format!("Applied edit instruction ({} chars).", elen),
        })
    );
}

/// `translate-sections-ja`: Translate H1/H2 manuscript sections to Japanese with SHA-256 staleness tracking.
#[allow(clippy::too_many_arguments)]
pub fn cmd_translate_sections_ja(
    project_dir: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    thinking_enabled: bool,
    temperature: Option<f64>,
    force_retranslate: bool,
    section_id: Option<&str>,
) {
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail(
            "NO_API_KEY",
            &format!(
                "No API key provided. Use --api-key, --api-key-env, or set PRA_LLM_KEY_{} environment variable.",
                slot.to_uppercase()
            ),
        );
    };

    let proj_path = Path::new(project_dir);
    if !proj_path.join("project.json").is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }
    let smap_path = proj_path.join("sections").join("section_map.json");
    if !smap_path.is_file() {
        emit::fail(
            "NO_SECTION_MAP",
            "sections/section_map.json not found. Run preprocess-docx first.",
        );
    }
    let Some(smap) = read_json_optional(&smap_path) else {
        emit::fail("READ_ERROR", "Failed to read or parse section_map.json.");
    };
    let all_sections = smap
        .get("sections")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if all_sections.is_empty() {
        emit::fail("NO_SECTIONS", "No sections found in section_map.json.");
    }

    let priority_names = [
        "abstract",
        "introduction",
        "aim_objective",
        "methods",
        "results",
        "discussion",
        "conclusion",
    ];
    let sections_to_translate: Vec<Value> = if let Some(sid) = section_id {
        let Some(found) = all_sections
            .iter()
            .find(|s| s.get("name").and_then(|v| v.as_str()) == Some(sid))
            .cloned()
        else {
            emit::fail(
                "BAD_SECTION_ID",
                &format!("Section '{}' not found in section_map.json.", sid),
            );
        };
        vec![found]
    } else {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for sec in &all_sections {
            let name = sec.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let level = sec.get("level");
            let is_top = level.is_none()
                || level.is_some_and(|v| v.is_null() || v.as_i64() == Some(0) || v.as_i64() == Some(1));
            if (priority_names.contains(&name) || is_top) && !name.is_empty() && seen.insert(name.to_string()) {
                out.push(sec.clone());
            }
        }
        out
    };

    let sections_dir = proj_path.join("sections");
    let mut section_texts = std::collections::HashMap::new();
    for sec in &sections_to_translate {
        let name = sec.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let p = sections_dir.join(format!("{}.txt", name));
        if let Ok(raw) = fs::read_to_string(&p) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                section_texts.insert(name.to_string(), trimmed.to_string());
            }
        }
    }
    if section_texts.is_empty() {
        emit::fail("NO_SECTION_TEXT", "No section text files found.");
    }

    let translations_dir = proj_path.join("translations");
    let existing_path = translations_dir.join("section_translations_ja.json");
    let existing: Map<String, Value> = read_json_optional(&existing_path)
        .and_then(|v| v.get("sections").and_then(|s| s.as_object()).cloned())
        .unwrap_or_default();

    let mut translations = existing.clone();
    let total = sections_to_translate
        .iter()
        .filter(|s| {
            s.get("name")
                .and_then(|v| v.as_str())
                .is_some_and(|n| section_texts.contains_key(n))
        })
        .count();
    let mut completed = sections_to_translate
        .iter()
        .filter(|s| {
            let Some(name) = s.get("name").and_then(|v| v.as_str()) else {
                return false;
            };
            let Some(text) = section_texts.get(name) else {
                return false;
            };
            existing
                .get(name)
                .and_then(|e| e.get("original_text_hash"))
                .and_then(|v| v.as_str())
                == Some(sha256_hex(text).as_str())
        })
        .count();

    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);

    for sec in &sections_to_translate {
        let name = sec.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let Some(text) = section_texts.get(name) else {
            continue;
        };
        let text_hash = sha256_hex(text);
        if !force_retranslate {
            if existing
                .get(name)
                .and_then(|e| e.get("original_text_hash"))
                .and_then(|v| v.as_str())
                == Some(text_hash.as_str())
            {
                continue;
            }
        }
        let heading = sec
            .get("heading")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(name);
        println!(
            "{}",
            json!({
                "event": "progress",
                "task": "translate-sections-ja",
                "step": "translating",
                "section": name,
                "heading": heading,
                "index": completed + 1,
                "total": total,
            })
        );

        let msgs = vec![
            json!({"role": "system", "content": TRANSLATION_SYSTEM_PROMPT}),
            json!({"role": "user", "content": format!("## Section: {}\n\n{}", heading, text)}),
        ];
        let max_tok = (text.chars().count() as u64 * 4).clamp(256, 16_384);
        let res = chat_completion(&prov, &msgs, max_tok, temperature, 120, thinking_enabled);
        if !res.ok {
            let _ = save_section_translations(&translations_dir, &translations, proj_path);
            emit::fail(
                "LLM_TRANSLATION_FAILED",
                &format!(
                    "Translation failed for section '{}': {}",
                    name,
                    res.error.as_deref().unwrap_or("Unknown error")
                ),
            );
        }
        let translated_text = res.content.as_deref().unwrap_or("").trim().to_string();
        translations.insert(
            name.to_string(),
            json!({
                "original_text_hash": text_hash,
                "translated_text": translated_text,
                "translated_at": jst_now_iso(),
            }),
        );
        completed += 1;
        if let Err(e) = save_section_translations(&translations_dir, &translations, proj_path) {
            emit::fail("WRITE_ERROR", &e);
        }
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "translate-sections-ja",
            "sections_translated": translations.len(),
            "total": total,
            "message": format!("Translation complete: {}/{} sections translated.", translations.len(), total),
        })
    );
}

/// `translate-novelty-content`: Translate novelty check output from English to Japanese.
#[allow(clippy::too_many_arguments)]
pub fn cmd_translate_novelty_content(
    project_dir: &str,
    content_kind: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
) {
    let task_id = "translate-novelty-content";
    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "kind": content_kind, "slot": slot})
    );
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("NO_API_KEY", "No API key provided for translation.");
    };

    let (src_file, out_file, is_json) = match content_kind {
        "summary" => ("novelty_summary.json", "novelty_summary_ja.txt", true),
        "merge" => ("deep_research_merged.md", "merged_research_ja.md", false),
        "assess" => ("novelty_assessment.md", "novelty_assessment_ja.md", false),
        "journal_fit" => ("novelty_review_journal_fit.md", "novelty_review_journal_fit_ja.md", false),
        "universal" => ("novelty_review_universal.md", "novelty_review_universal_ja.md", false),
        "journal_tier" => ("novelty_review_journal_tier.md", "novelty_review_journal_tier_ja.md", false),
        "achievement" => ("novelty_achievement.md", "novelty_achievement_ja.md", false),
        _ => emit::fail("INVALID_KIND", &format!("Unknown novelty content kind: {}", content_kind)),
    };

    let novelty_dir = Path::new(project_dir).join("outputs").join("novelty");
    let src_path = novelty_dir.join(src_file);
    if !src_path.is_file() {
        emit::fail(
            "NO_CONTENT",
            &format!("Novelty content not found: {}. Run the corresponding step first.", src_path.display()),
        );
    }

    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "read_source", "percent": 20, "kind": content_kind})
    );

    let source_text = if is_json {
        let Some(data) = read_json_optional(&src_path) else {
            emit::fail("READ_ERROR", "Failed to read or parse novelty_summary.json");
        };
        let mut lines = Vec::new();
        for (key, label) in [
            ("research_topic", "Research Topic"),
            ("objective", "Objective"),
            ("sample_summary", "Sample Summary"),
            ("design", "Design"),
            ("methods_summary", "Methods Summary"),
            ("measures", "Measures"),
            ("statistics", "Statistics"),
            ("findings", "Findings"),
            ("claimed_contributions", "Claimed Contributions"),
        ] {
            if let Some(val) = data.get(key).and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                lines.push(format!("{}: {}", label, val));
            }
        }
        for (nkey, label) in [
            ("novelty_theme", "Theme"),
            ("novelty_sample", "Sample"),
            ("novelty_methods", "Methods"),
            ("novelty_statistics", "Statistics"),
            ("novelty_data_rarity", "Data Rarity"),
            ("novelty_practical_significance", "Practical Significance"),
        ] {
            if let Some(val) = data.get(nkey).and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                if !val.contains("No particular novelty") {
                    lines.push(format!("{}: {}", label, val));
                }
            }
        }
        lines.join("\n\n")
    } else {
        match fs::read_to_string(&src_path) {
            Ok(c) => c,
            Err(e) => emit::fail("READ_ERROR", &format!("Failed to read {}: {}", src_path.display(), e)),
        }
    };

    if source_text.trim().is_empty() {
        println!(
            "{}",
            json!({
                "event": "done",
                "task": task_id,
                "kind": content_kind,
                "translated": false,
                "message": "No content to translate.",
            })
        );
        return;
    }

    println!(
        "{}",
        json!({
            "event": "progress",
            "task": task_id,
            "step": "calling_llm",
            "percent": 50,
            "kind": content_kind,
            "slot": slot,
            "text_length": source_text.chars().count(),
        })
    );

    let system_prompt = "You are a professional academic translator specializing in medicine, psychology, \
and social sciences. Translate the following content from English to Japanese. \
Use formal academic Japanese appropriate for scholarly contexts. \
Preserve technical terms accurately (e.g., RCT → RCT, GEE → GEE). \
Preserve all Markdown formatting, JSON structure references, and section headers. \
Output ONLY the translated text, with no additional commentary.";

    let mut user_msg = format!(
        "Translate the following {} content to Japanese:\n\n{}",
        content_kind, source_text
    );
    if user_msg.chars().count() > 60_000 {
        user_msg = format!(
            "{}\n\n[Content truncated for translation]",
            truncate_chars(&user_msg, 60_000)
        );
    }

    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let msgs = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": user_msg}),
    ];
    let res = chat_completion(&prov, &msgs, 16_384, Some(0.0), 300, false);
    if !res.ok {
        emit::fail(
            "LLM_CONNECTION_FAILED",
            &format!(
                "Translation LLM call failed: {}",
                res.error.as_deref().unwrap_or("Unknown error")
            ),
        );
    }
    let translated_text = res.content.as_deref().unwrap_or("").trim().to_string();

    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "save", "percent": 80, "kind": content_kind})
    );

    let out_path = novelty_dir.join(out_file);
    if let Err(e) = fs::write(&out_path, &translated_text) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", out_path.display(), e));
    }

    let tlen = translated_text.chars().count();
    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "kind": content_kind,
            "slot": slot,
            "model": res.model,
            "translated_text": translated_text,
            "translated_length": tlen,
            "message": format!("Translated {} content to Japanese ({} chars).", content_kind, tlen),
        })
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_en_section_for_translation() {
        let bilingual = "# 全体所感\n\n日本語。\n\n---\n\n# General Impressions\n\nEnglish body.";
        assert_eq!(extract_en_section_for_translation(bilingual), "English body.");

        let mono = "## Verdict\n\nMinor Revision";
        assert_eq!(extract_en_section_for_translation(mono), mono);
    }
}
