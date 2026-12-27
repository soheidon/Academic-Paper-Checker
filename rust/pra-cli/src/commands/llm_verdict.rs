//! LLM solution suggestion and verdict generation/editing commands:
//! - `suggest-solution`
//! - `generate-verdict`
//! - `generate-verdict-detail`
//! - `edit-verdict`

use std::fs;
use std::path::Path;

use chrono::{FixedOffset, Utc};
use regex::Regex;
use serde_json::{json, Value};

use crate::emit;
use crate::json_repair::parse_llm_json;
use crate::llm_client::{chat_completion, resolve_llm_api_key, LlmProvider};
use crate::llm_prompts::{build_solution_suggestion_messages, truncate_chars};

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

fn collect_verdict_context(project_dir: &Path) -> (String, String, String, String) {
    let check_dirs = [
        ("structure", "構成"),
        ("expression", "表現"),
        ("methods_stats", "方法・統計"),
        ("logic_argument", "論理・主張"),
        ("figure_table", "図表"),
        ("ethics", "倫理・利益相反"),
    ];

    let mut all_findings_text: Vec<String> = Vec::new();
    for (check_key, label_ja) in check_dirs {
        let merged_path = project_dir
            .join("outputs")
            .join(check_key)
            .join("merged.section.json");
        if !merged_path.is_file() {
            continue;
        }
        match read_json_optional(&merged_path) {
            Some(data) => {
                all_findings_text.push(format!("## {} ({})\n", label_ja, check_key));
                if let Some(summary) = data
                    .get("summary")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    all_findings_text.push(format!("Summary: {}\n", summary));
                }
                let findings = data
                    .get("findings")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                if !findings.is_empty() {
                    for fi in findings {
                        let sev = fi.get("severity").and_then(|v| v.as_str()).unwrap_or("");
                        let cat = fi.get("category").and_then(|v| v.as_str()).unwrap_or("");
                        let issue = fi.get("issue").and_then(|v| v.as_str()).unwrap_or("");
                        all_findings_text.push(format!("- [{}] [{}] {}", sev, cat, issue));
                    }
                } else {
                    all_findings_text.push("(No findings)".to_string());
                }
                all_findings_text.push(String::new());
            }
            None => {
                all_findings_text.push(format!("## {} — (could not read)\n", label_ja));
            }
        }
    }

    let novelty_text = fs::read_to_string(
        project_dir
            .join("outputs")
            .join("novelty")
            .join("novelty_assessment.md"),
    )
    .ok()
    .map(|s| truncate_chars(&s, 3000).to_string())
    .unwrap_or_default();

    let achievement_text = fs::read_to_string(
        project_dir
            .join("outputs")
            .join("novelty")
            .join("novelty_achievement.md"),
    )
    .ok()
    .map(|s| truncate_chars(&s, 2000).to_string())
    .unwrap_or_default();

    let abstract_text = fs::read_to_string(
        project_dir
            .join("outputs")
            .join("sections")
            .join("abstract.txt"),
    )
    .ok()
    .map(|s| truncate_chars(&s, 1500).to_string())
    .unwrap_or_default();

    (
        all_findings_text.join("\n"),
        novelty_text,
        achievement_text,
        abstract_text,
    )
}

/// Extract only the Verdict section from `Review_comments.md`, stripping existing Reasoning/KS/KC.
pub fn extract_verdict_only(raw_content: &str) -> String {
    let normalized = raw_content.trim().replace("\r\n", "\n").replace('\r', "\n");
    let split_re =
        Regex::new(r"\n(?:## (?:Reasoning|Key Strengths|Key Concerns|Verdict Confidence))")
            .unwrap();
    let head = match split_re.find(&normalized) {
        Some(m) => normalized[..m.start()].trim(),
        None => normalized.trim(),
    };
    let tail_re = Regex::new(r"\n*---\s*$").unwrap();
    tail_re.replace(head, "").trim().to_string()
}

/// Parse bilingual `JA --- EN` content from `Review_comments.md`.
pub fn parse_bilingual_verdict(raw_content: &str) -> (String, String, String, String) {
    let normalized = raw_content.replace("\r\n", "\n").replace('\r', "\n");
    let mut ja_text = String::new();
    let mut en_text = normalized.clone();
    if let Some(pos) = normalized.find("\n\n---\n\n") {
        let before = normalized[..pos].trim();
        let after = normalized[pos + 7..].trim();
        let ja_re = Regex::new(r"[\u3040-\u30FF\u4E00-\u9FFF]").unwrap();
        let ja_like = ja_re.is_match(before) || before.starts_with("# 投稿準備状況");
        if ja_like {
            ja_text = before.to_string();
            en_text = after.to_string();
        } else {
            ja_text = after.to_string();
            en_text = before.to_string();
        }
    }

    let mut ja_header = "# 投稿準備状況".to_string();
    let mut ja_body = ja_text.clone();
    if ja_text.starts_with("# ") {
        if let Some(nl) = ja_text.find('\n') {
            ja_header = ja_text[..nl].trim().to_string();
            ja_body = ja_text[nl..].trim().to_string();
        }
    }

    let mut en_header = "# Submission Readiness".to_string();
    let mut en_body = en_text.clone();
    if en_text.starts_with("# ") {
        if let Some(nl) = en_text.find('\n') {
            en_header = en_text[..nl].trim().to_string();
            en_body = en_text[nl..].trim().to_string();
        }
    }
    (ja_header, ja_body, en_header, en_body)
}

/// `suggest-solution`: Generate a concrete solution suggestion for a specific finding.
#[allow(clippy::too_many_arguments)]
pub fn cmd_suggest_solution(
    project_dir: &str,
    check_name: &str,
    slot: &str,
    finding_id: &str,
    default_prompt: &str,
    additional_prompt: &str,
    include_in_output: bool,
    system_prompt_override: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    temperature: f64,
    thinking_enabled: bool,
) {
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("MISSING_API_KEY", "No API key provided.");
    };

    let proj_path = Path::new(project_dir);
    let merged_path = proj_path
        .join("outputs")
        .join(check_name)
        .join("merged.section.json");
    if !merged_path.is_file() {
        emit::fail(
            "NO_MERGED_RESULT",
            &format!(
                "merged.section.json not found in outputs/{}/. Run merge-section first.",
                check_name
            ),
        );
    }
    let Some(merged) = read_json_optional(&merged_path) else {
        emit::fail("READ_ERROR", "Failed to read or parse merged.section.json");
    };
    let finding = merged
        .get("comments")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|c| c.get("comment_id").and_then(|v| v.as_str()) == Some(finding_id))
        });
    let Some(finding) = finding else {
        emit::fail(
            "FINDING_NOT_FOUND",
            &format!(
                "Finding with comment_id '{}' not found in merged result.",
                finding_id
            ),
        );
    };

    let mut manuscript_excerpt = String::new();
    let section_name = finding
        .get("location")
        .and_then(|l| l.get("section"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !section_name.is_empty() {
        let sec_low = section_name.to_lowercase();
        let sections_dir = proj_path.join("outputs").join("sections");
        if let Ok(entries) = fs::read_dir(&sections_dir) {
            for entry in entries.flatten() {
                let fname = entry.file_name().to_string_lossy().to_string();
                if fname.ends_with(".txt") && fname.to_lowercase().contains(&sec_low) {
                    if let Ok(txt) = fs::read_to_string(entry.path()) {
                        manuscript_excerpt = txt;
                        break;
                    }
                }
            }
        }
        if manuscript_excerpt.is_empty() {
            if let Some(mf) =
                read_json_optional(&proj_path.join("outputs").join("manuscript_full.json"))
            {
                if let Some(paras) = mf.get("paragraphs").and_then(|v| v.as_array()) {
                    for p in paras {
                        if p.get("section")
                            .and_then(|v| v.as_str())
                            .is_some_and(|s| s.to_lowercase() == sec_low)
                        {
                            manuscript_excerpt
                                .push_str(p.get("text").and_then(|v| v.as_str()).unwrap_or(""));
                            manuscript_excerpt.push('\n');
                        }
                    }
                    if manuscript_excerpt.is_empty() {
                        for p in paras {
                            if p.get("section").and_then(|v| v.as_str()).is_some_and(|s| {
                                let l = s.to_lowercase();
                                l == "abstract" || l == "概要"
                            }) {
                                manuscript_excerpt
                                    .push_str(p.get("text").and_then(|v| v.as_str()).unwrap_or(""));
                                manuscript_excerpt.push('\n');
                            }
                        }
                    }
                }
            }
        }
    }

    let add_opt = if additional_prompt.trim().is_empty() {
        None
    } else {
        Some(additional_prompt)
    };
    let sys_opt = if system_prompt_override.trim().is_empty() {
        None
    } else {
        Some(system_prompt_override)
    };
    let messages = build_solution_suggestion_messages(
        finding,
        &manuscript_excerpt,
        default_prompt,
        add_opt,
        sys_opt,
    );

    println!(
        "{}",
        json!({
            "event": "progress",
            "task": "suggest-solution",
            "step": "calling_llm",
            "check": check_name,
            "finding_id": finding_id,
        })
    );

    let (max_tok, timeout_sec) = if thinking_enabled {
        (16_384u64, 300u64)
    } else {
        (4_096u64, 120u64)
    };
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let result = chat_completion(
        &prov,
        &messages,
        max_tok,
        Some(temperature),
        timeout_sec,
        thinking_enabled,
    );
    if !result.ok {
        emit::fail(
            "LLM_CALL_FAILED",
            &format!(
                "LLM call failed: {}",
                result.error.as_deref().unwrap_or("Unknown error")
            ),
        );
    }

    let raw_content = result.content.as_deref().unwrap_or("");
    let reasoning = result.reasoning_content.as_deref().unwrap_or("");
    let parsed = parse_llm_json(raw_content).or_else(|| {
        if !reasoning.is_empty() {
            parse_llm_json(reasoning)
        } else {
            None
        }
    });
    let Some(parsed) = parsed else {
        let preview = if !raw_content.is_empty() {
            truncate_chars(raw_content, 500).to_string()
        } else if !reasoning.is_empty() {
            format!(
                "(content empty, reasoning_content: {})",
                truncate_chars(reasoning, 500)
            )
        } else {
            "(both content and reasoning_content empty)".to_string()
        };
        emit::fail(
            "PARSE_ERROR",
            &format!(
                "Failed to parse LLM response as JSON. Raw content (first 500 chars): {}",
                preview
            ),
        );
    };

    let solution_en = parsed
        .get("solution")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let solution_ja = parsed
        .get("solution_ja")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if solution_en.is_empty() && solution_ja.is_empty() {
        emit::fail("EMPTY_SOLUTION", "LLM returned empty solution");
    }

    let out_dir = proj_path.join("outputs").join(check_name);
    if let Err(e) = fs::create_dir_all(&out_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create output dir: {}", e));
    }
    let solutions_path = out_dir.join("solutions.json");
    let now = jst_now_iso();
    let entry = json!({
        "finding_id": finding_id,
        "default_prompt": default_prompt,
        "additional_prompt": additional_prompt,
        "include_in_output": include_in_output,
        "solution": solution_en,
        "solution_ja": solution_ja,
        "generated_at": now,
    });

    let solutions_data = match read_json_optional(&solutions_path) {
        Some(mut d) if d.is_object() => {
            let mut existing: Vec<Value> = d
                .get("solutions")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|s| s.get("finding_id").and_then(|v| v.as_str()) != Some(finding_id))
                .collect();
            existing.push(entry);
            if let Some(obj) = d.as_object_mut() {
                obj.insert("solutions".to_string(), json!(existing));
                obj.insert("generated_at".to_string(), json!(now));
            }
            d
        }
        _ => json!({
            "check_name": check_name,
            "generated_at": now,
            "solutions": [entry],
        }),
    };

    if let Err(e) = fs::write(
        &solutions_path,
        serde_json::to_string_pretty(&solutions_data).unwrap_or_default(),
    ) {
        emit::fail("WRITE_ERROR", &format!("Failed to write solutions.json: {}", e));
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": "suggest-solution",
            "check": check_name,
            "finding_id": finding_id,
            "message": "Solution suggestion generated successfully.",
        })
    );
}

/// `generate-verdict`: Generate an accept/reject verdict based on all review check findings.
#[allow(clippy::too_many_arguments)]
pub fn cmd_generate_verdict(
    project_dir: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    verdict_only: bool,
) {
    let task_id = "generate-verdict";
    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot})
    );
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("NO_API_KEY", "No API key provided.");
    };

    let proj_path = Path::new(project_dir);
    let (findings_combined, novelty_text, achievement_text, abstract_text) =
        collect_verdict_context(proj_path);
    if findings_combined.trim().is_empty() {
        emit::fail(
            "NO_FINDINGS",
            "No review check findings found. Run review checks first.",
        );
    }

    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 50, "slot": slot})
    );

    let system_prompt = if verdict_only {
        "You are a submission readiness checker helping authors evaluate their manuscript before submission. \
You are given the findings from a comprehensive pre-submission check of a manuscript, \
covering 構成 (Structure), 表現 (Expression), 方法・統計 (Methods & Statistics), \
論理・主張 (Logic & Argument), 図表 (Figures & Tables), and 倫理・利益相反 (Ethics & COI). \
You also have novelty assessment data. \
Based on ALL of these, evaluate the appropriateness of each possible readiness level. \
Assign a confidence percentage (0-100) to each of the four options. \
The four percentages MUST sum to exactly 100. \
Consider whether the problems are fundamental (reject) or fixable (minor/major revision). \
Output ONLY the confidence distribution in the following format:\n\n\
## Verdict\n\n\
**Confidence Distribution:**\n\n\
- Accept: <percent>%\n\
- Minor Revision: <percent>%\n\
- Major Revision: <percent>%\n\
- Reject: <percent>%\n\n\
Do NOT include Reasoning, Key Strengths, or Key Concerns. \
Output ONLY the Verdict section with confidence distribution, no additional commentary."
    } else {
        "You are a submission readiness checker helping authors evaluate their manuscript before submission. \
You are given the findings from a comprehensive pre-submission check of a manuscript, \
covering 構成 (Structure), 表現 (Expression), 方法・統計 (Methods & Statistics), \
論理・主張 (Logic & Argument), 図表 (Figures & Tables), and 倫理・利益相反 (Ethics & COI). \
You also have novelty assessment data. \
Based on ALL of these, assess the submission readiness. \
Choose one: Ready for Submission, Ready with Minor Changes, Needs Revision Before Submission, or Major Rework Recommended. \
Provide your reasoning, weighing the severity and number of issues across all categories. \
Consider whether the problems are fundamental (reject) or fixable (minor/major revision). \
Output in the following format:\n\n\
## Verdict\n\n**Verdict: [Accept / Minor Revision / Major Revision / Reject]**\n\n\
## Reasoning\n\n(Your detailed reasoning here, referencing specific findings)\n\n\
## Key Strengths\n\n- ...\n\n\
## Key Concerns\n\n- ...\n\
Output ONLY the verdict and reasoning, no additional commentary."
    };

    let mut user_msg = format!("## Review Check Findings\n\n{}", findings_combined);
    if !novelty_text.is_empty() {
        user_msg.push_str(&format!("\n## Novelty Assessment\n\n{}\n", novelty_text));
    }
    if !achievement_text.is_empty() {
        user_msg.push_str(&format!("\n## Novelty Achievement\n\n{}\n", achievement_text));
    }
    if !abstract_text.is_empty() {
        user_msg.push_str(&format!("\n## Abstract\n\n{}\n", abstract_text));
    }
    if user_msg.chars().count() > 50_000 {
        user_msg = format!("{}\n\n[Content truncated]", truncate_chars(&user_msg, 50_000));
    }

    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let msgs = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": user_msg}),
    ];
    let res = chat_completion(&prov, &msgs, 8192, Some(0.3), 300, false);
    if !res.ok {
        emit::fail(
            "LLM_CONNECTION_FAILED",
            &format!(
                "Verdict LLM call failed: {}",
                res.error.as_deref().unwrap_or("Unknown error")
            ),
        );
    }
    let verdict_text = res.content.as_deref().unwrap_or("").trim().to_string();
    if verdict_text.is_empty() {
        emit::fail("EMPTY_RESULT", "LLM returned empty content.");
    }

    let out_dir = proj_path.join("outputs").join("final").join("_data");
    if let Err(e) = fs::create_dir_all(&out_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create output dir: {}", e));
    }
    let out_path = out_dir.join("Review_comments.md");
    if let Err(e) = fs::write(&out_path, &verdict_text) {
        emit::fail("WRITE_ERROR", &format!("Failed to write Review_comments.md: {}", e));
    }

    let vlen = verdict_text.chars().count();
    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "model": res.model,
            "verdict_length": vlen,
            "message": format!("Verdict {}generated ({} chars).", if verdict_only { "(only) " } else { "" }, vlen),
        })
    );
}

/// `generate-verdict-detail`: Generate Reasoning, Key Strengths, and Key Concerns for an existing Verdict.
#[allow(clippy::too_many_arguments)]
pub fn cmd_generate_verdict_detail(
    project_dir: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
) {
    let task_id = "generate-verdict-detail";
    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot})
    );
    let proj_path = Path::new(project_dir);
    let verdict_path = proj_path
        .join("outputs")
        .join("final")
        .join("_data")
        .join("Review_comments.md");
    if !verdict_path.is_file() {
        emit::fail(
            "NO_CONTENT",
            "Review_comments.md not found. Generate the verdict first.",
        );
    }
    let raw_content = match fs::read_to_string(&verdict_path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read Review_comments.md: {}", e)),
    };
    let has_bilingual_sep = raw_content.replace("\r\n", "\n").contains("\n\n---\n\n");
    let (ja_header, ja_body, en_header, en_body) = if has_bilingual_sep {
        parse_bilingual_verdict(&raw_content)
    } else {
        (String::new(), String::new(), String::new(), raw_content.clone())
    };
    let verdict_only = extract_verdict_only(&en_body);

    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("NO_API_KEY", "No API key provided.");
    };

    let (findings_combined, novelty_text, achievement_text, abstract_text) =
        collect_verdict_context(proj_path);
    if findings_combined.trim().is_empty() {
        emit::fail(
            "NO_FINDINGS",
            "No review check findings found. Run review checks first.",
        );
    }

    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 50, "slot": slot})
    );

    let system_prompt = "You are a submission readiness checker. \
You are given a readiness assessment (Ready for Submission / Ready with Minor Changes / Needs Revision Before Submission / Major Rework Recommended) that has already been made \
for a manuscript, along with the full check findings. \
Your task is to write the Reasoning, Key Strengths, and Key Concerns \
that justify and support the given readiness level. \
CRITICAL: The Reasoning MUST be consistent with the specific Verdict given below. \
If the Verdict is Accept, write reasoning that emphasizes the manuscript's strengths and why it meets the journal's standards. \
If the Verdict is Minor Revision, explain what minor issues need fixing and why they don't undermine the core contribution. \
If the Verdict is Major Revision, detail the significant weaknesses and explain what major changes are required. \
If the Verdict is Reject, explain the fundamental flaws that make the manuscript unacceptable. \
Output in the following format:\n\n\
## Reasoning\n\n(Detailed reasoning referencing specific findings, explaining why this verdict was reached)\n\n\
## Key Strengths\n\n- ...\n\n\
## Key Concerns\n\n- ...\n\n\
Output ONLY these three sections, no additional commentary. \
Do NOT include a Verdict section.";

    let mut user_msg = format!(
        "## Verdict\n\n{}\n\n## Review Check Findings\n\n{}",
        verdict_only, findings_combined
    );
    if !novelty_text.is_empty() {
        user_msg.push_str(&format!("\n## Novelty Assessment\n\n{}\n", novelty_text));
    }
    if !achievement_text.is_empty() {
        user_msg.push_str(&format!("\n## Novelty Achievement\n\n{}\n", achievement_text));
    }
    if !abstract_text.is_empty() {
        user_msg.push_str(&format!("\n## Abstract\n\n{}\n", abstract_text));
    }
    if user_msg.chars().count() > 50_000 {
        user_msg = format!("{}\n\n[Content truncated]", truncate_chars(&user_msg, 50_000));
    }

    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let msgs = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": user_msg}),
    ];
    let res = chat_completion(&prov, &msgs, 8192, Some(0.3), 300, false);
    if !res.ok {
        emit::fail(
            "LLM_CONNECTION_FAILED",
            &format!(
                "Verdict detail LLM call failed: {}",
                res.error.as_deref().unwrap_or("Unknown error")
            ),
        );
    }
    let detail_text = res.content.as_deref().unwrap_or("").trim().to_string();
    if detail_text.is_empty() {
        emit::fail("EMPTY_RESULT", "LLM returned empty content.");
    }

    let full_text = if has_bilingual_sep && !ja_body.is_empty() {
        format!(
            "{}\n\n{}\n\n---\n\n{}\n\n{}\n\n{}\n",
            ja_header, ja_body, en_header, verdict_only, detail_text
        )
    } else {
        format!("{}\n\n{}", verdict_only, detail_text)
    };
    if let Err(e) = fs::write(&verdict_path, &full_text) {
        emit::fail("WRITE_ERROR", &format!("Failed to write Review_comments.md: {}", e));
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "model": res.model,
            "verdict_length": verdict_only.chars().count(),
            "detail_length": detail_text.chars().count(),
            "message": format!("Verdict detail generated ({} chars).", detail_text.chars().count()),
        })
    );
}

/// `edit-verdict`: Apply user instructions to edit the verdict detail while preserving the Verdict.
#[allow(clippy::too_many_arguments)]
pub fn cmd_edit_verdict(
    project_dir: &str,
    instruction: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
) {
    let task_id = "edit-verdict";
    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot})
    );
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("NO_API_KEY", "No API key provided.");
    };

    let proj_path = Path::new(project_dir);
    let verdict_path = proj_path
        .join("outputs")
        .join("final")
        .join("_data")
        .join("Review_comments.md");
    if !verdict_path.is_file() {
        emit::fail(
            "NO_CONTENT",
            "Review_comments.md not found. Generate the verdict first.",
        );
    }
    let current = match fs::read_to_string(&verdict_path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read Review_comments.md: {}", e)),
    };

    let (ja_header, ja_body, en_header, en_text) = parse_bilingual_verdict(&current);
    let (findings_combined, novelty_text, achievement_text, abstract_text) =
        collect_verdict_context(proj_path);

    let v_re = Regex::new(r"(?s)^(## Verdict\s*\n\s*\*\*Verdict:.*?\*\*\s*)").unwrap();
    let (verdict_section, editable_sections) = match v_re.find(&en_text) {
        Some(m) => (m.as_str().to_string(), en_text[m.end()..].trim().to_string()),
        None => (String::new(), en_text.clone()),
    };

    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 50, "slot": slot})
    );

    let system_prompt = "You are a submission readiness checker. You are given:\n\
1. The Reasoning, Key Strengths, and Key Concerns sections of a readiness assessment\n\
2. The complete check findings across 構成 (Structure), \
表現 (Expression), 方法・統計 (Methods & Statistics), \
論理・主張 (Logic & Argument), 図表 (Figures & Tables), \
and 倫理・利益相反 (Ethics & COI)\n\
3. Novelty assessment data\n\n\
Apply the user's instruction to modify the Reasoning, Key Strengths, \
and Key Concerns. \
Base all changes on the provided review findings and data — \
do NOT introduce new facts, references, or information from outside. \
Preserve the overall Markdown structure and section headers \
(## Reasoning, ## Key Strengths, ## Key Concerns). \
Do NOT include a ## Verdict section in your output. \
Output ONLY the modified Reasoning, Key Strengths, and Key Concerns \
in English, no additional commentary.";

    let mut user_msg = format!(
        "## Current Reasoning, Key Strengths, and Key Concerns\n\n{}\n\n## Review Check Findings\n\n{}",
        editable_sections, findings_combined
    );
    if !novelty_text.is_empty() {
        user_msg.push_str(&format!("\n## Novelty Assessment\n\n{}\n", novelty_text));
    }
    if !achievement_text.is_empty() {
        user_msg.push_str(&format!("\n## Novelty Achievement\n\n{}\n", achievement_text));
    }
    if !abstract_text.is_empty() {
        user_msg.push_str(&format!("\n## Abstract\n\n{}\n", abstract_text));
    }
    user_msg.push_str(&format!(
        "\n## Instruction\n\n{}\n\nApply the instruction above to modify the verdict. Return the complete modified verdict in English.",
        instruction
    ));
    if user_msg.chars().count() > 60_000 {
        user_msg = format!("{}\n\n[Content truncated]", truncate_chars(&user_msg, 60_000));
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
                "Edit verdict LLM call failed: {}",
                res.error.as_deref().unwrap_or("Unknown error")
            ),
        );
    }
    let edited_en = res.content.as_deref().unwrap_or("").trim().to_string();
    if edited_en.is_empty() {
        emit::fail("EMPTY_RESULT", "LLM returned empty content.");
    }

    let full_en = if verdict_section.is_empty() {
        edited_en.clone()
    } else {
        format!("{}\n\n{}", verdict_section, edited_en)
    };
    let new_content = format!("{}\n\n{}\n\n---\n\n{}\n\n{}\n", ja_header, ja_body, en_header, full_en);
    if let Err(e) = fs::write(&verdict_path, new_content) {
        emit::fail("WRITE_ERROR", &format!("Failed to write Review_comments.md: {}", e));
    }

    let elen = edited_en.chars().count();
    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "model": res.model,
            "edited_length": elen,
            "message": format!("Applied edit instruction to verdict detail ({} chars).", elen),
        })
    );
}

/// `re-evaluate`: Adjudicate disputed findings in external_check.json and write reevaluation.json.
#[allow(clippy::too_many_arguments)]
pub fn cmd_re_evaluate(
    project_dir: &str,
    check_name: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    thinking_enabled: bool,
    temperature: Option<f64>,
) {
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail(
            "MISSING_API_KEY",
            "No API key provided (use --api-key or --api-key-env).",
        );
    };

    let check_dir = Path::new(project_dir).join("outputs").join(check_name);
    let ec_path = check_dir.join("external_check.json");
    if !ec_path.is_file() {
        emit::fail(
            "NO_EXTERNAL_CHECK",
            "No external evaluation found. Run external check first.",
        );
    }
    let Some(ec_data) = read_json_optional(&ec_path) else {
        emit::fail("READ_ERROR", "Failed to read or parse external_check.json");
    };

    let disputed: Vec<Value> = ec_data
        .get("verdicts")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|v| {
                    matches!(
                        v.get("verdict").and_then(|x| x.as_str()),
                        Some("disagree") | Some("partial")
                    )
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    if disputed.is_empty() {
        println!(
            "{}",
            json!({
                "event": "done",
                "task": "re-evaluate",
                "check": check_name,
                "slot": slot,
                "disputed_count": 0,
                "message": "No disputed items found — nothing to re-evaluate.",
            })
        );
        return;
    }

    println!(
        "{}",
        json!({
            "event": "progress",
            "task": "re-evaluate",
            "step": "load",
            "percent": 10,
            "check": check_name,
            "disputed_count": disputed.len(),
        })
    );

    let merged_path = check_dir.join("merged.section.json");
    if !merged_path.is_file() {
        emit::fail(
            "NO_MERGED_RESULT",
            "No merged result found. Run merge-section first.",
        );
    }
    let Some(merged) = read_json_optional(&merged_path) else {
        emit::fail("READ_ERROR", "Failed to read or parse merged.section.json");
    };
    let comment_map: std::collections::HashMap<String, Value> = merged
        .get("comments")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|c| {
                    c.get("comment_id")
                        .and_then(|v| v.as_str())
                        .map(|id| (id.to_string(), c.clone()))
                })
                .collect()
        })
        .unwrap_or_default();

    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let (max_tok, timeout_sec) = if thinking_enabled {
        (16_384u64, 300u64)
    } else {
        (4_096u64, 120u64)
    };
    let temp = temperature.unwrap_or(0.0);

    let mut verdicts: Vec<Value> = Vec::new();
    for (i, dv) in disputed.iter().enumerate() {
        let cid = dv.get("comment_id").and_then(|v| v.as_str()).unwrap_or("");
        let Some(comment) = comment_map.get(cid) else {
            continue;
        };
        let dv_verdict = dv.get("verdict").and_then(|v| v.as_str()).unwrap_or("");
        let verdict_label = match dv_verdict {
            "disagree" => "disagree (this criticism is unnecessary)",
            "partial" => "partial (partially agree)",
            other => other,
        };
        let suggested = comment
            .get("suggested_author_comment")
            .or_else(|| comment.get("suggested_comment"))
            .and_then(|v| v.as_str())
            .unwrap_or("");

        let msgs = vec![
            json!({
                "role": "system",
                "content": "You are a pre-submission manuscript checker. An automated check and an external evaluation disagree about the finding below. Judge which opinion is correct, then write the final comment text that will be shown to the paper's authors. Respond in JSON."
            }),
            json!({
                "role": "user",
                "content": format!(
                    "## Review Tool's Finding\n- Severity: {}\n- Category: {}\n- Issue: {}\n- Suggested revision: {}\n\n\
## External Evaluation's Objection\n- Verdict: {}\n- Reasoning: {}\n\n\
## Instructions\n\
1. Judge whose opinion is correct and respond in JSON.\n\
2. Write the final comment text (author_comment / author_comment_ja) as if addressing the paper's authors directly. Use polite, constructive academic language. Do NOT mention the tool, external evaluation, or this adjudication process.\n\
3. If verdict is tool_correct: restate the tool's finding in clear, author-facing language.\n\
4. If verdict is external_correct: set author_comment to null (the criticism should be dismissed).\n\
5. If verdict is partial: write a modified version incorporating the valid portions of both sides.\n\n\
Respond in this JSON format:\n\
{{\"comment_id\": \"{}\", \"verdict\": \"tool_correct\"|\"external_correct\"|\"partial\", \"reasoning\": \"Brief explanation of your judgment (English, internal use only)\", \"reasoning_ja\": \"Brief explanation of your judgment (Japanese, internal use only)\", \"author_comment\": \"Final comment for authors (English, or null if dismissed)\", \"author_comment_ja\": \"Final comment for authors (Japanese, or null if dismissed)\"}}",
                    comment.get("severity").and_then(|v| v.as_str()).unwrap_or("unknown"),
                    comment.get("category").and_then(|v| v.as_str()).unwrap_or(""),
                    comment.get("issue").and_then(|v| v.as_str()).unwrap_or(""),
                    suggested,
                    verdict_label,
                    dv.get("reasoning").and_then(|v| v.as_str()).unwrap_or(""),
                    cid,
                )
            }),
        ];

        println!(
            "{}",
            json!({
                "event": "progress",
                "task": "re-evaluate",
                "step": "calling_llm",
                "percent": 20 + ((i as f64 / disputed.len().max(1) as f64) * 60.0) as u64,
                "check": check_name,
                "current": i + 1,
                "total": disputed.len(),
                "comment_id": cid,
            })
        );

        let res = chat_completion(&prov, &msgs, max_tok, Some(temp), timeout_sec, thinking_enabled);
        if !res.ok {
            verdicts.push(json!({
                "comment_id": cid,
                "verdict": "error",
                "reasoning": format!("LLM call failed: {}", res.error.as_deref().unwrap_or("Unknown")),
            }));
            continue;
        }
        let Some(parsed) = parse_llm_json(res.content.as_deref().unwrap_or("")) else {
            verdicts.push(json!({
                "comment_id": cid,
                "verdict": "error",
                "reasoning": "Failed to parse LLM response as JSON",
            }));
            continue;
        };
        verdicts.push(json!({
            "comment_id": cid,
            "verdict": parsed.get("verdict").and_then(|v| v.as_str()).unwrap_or("unknown"),
            "reasoning": parsed.get("reasoning").and_then(|v| v.as_str()).unwrap_or(""),
            "reasoning_ja": parsed.get("reasoning_ja").and_then(|v| v.as_str()).unwrap_or(""),
            "author_comment": parsed.get("author_comment").cloned().unwrap_or(Value::Null),
            "author_comment_ja": parsed.get("author_comment_ja").cloned().unwrap_or(Value::Null),
        }));
    }

    println!(
        "{}",
        json!({"event": "progress", "task": "re-evaluate", "step": "save", "percent": 90, "check": check_name})
    );

    if let Err(e) = fs::create_dir_all(&check_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create output dir: {}", e));
    }
    let output = json!({
        "check_name": check_name,
        "generated_at": jst_now_iso(),
        "model": model,
        "slot": slot,
        "verdicts": verdicts,
    });
    let out_path = check_dir.join("reevaluation.json");
    if let Err(e) = fs::write(&out_path, serde_json::to_string_pretty(&output).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to write reevaluation.json: {}", e));
    }

    let count = |label: &str| {
        verdicts
            .iter()
            .filter(|v| v.get("verdict").and_then(|x| x.as_str()) == Some(label))
            .count()
    };
    let tool_correct = count("tool_correct");
    let external_correct = count("external_correct");
    let partial = count("partial");
    let errors = count("error");
    let err_suffix = if errors > 0 {
        format!(", {} errors", errors)
    } else {
        String::new()
    };
    println!(
        "{}",
        json!({
            "event": "done",
            "task": "re-evaluate",
            "check": check_name,
            "slot": slot,
            "disputed_count": disputed.len(),
            "tool_correct": tool_correct,
            "external_correct": external_correct,
            "partial": partial,
            "errors": errors,
            "message": format!("Re-evaluation complete ({} tool, {} external, {} partial{}).", tool_correct, external_correct, partial, err_suffix),
        })
    );
}

/// `overall-assessment-compose`: Compose final overall assessment (EN + JA) from selected candidates.
#[allow(clippy::too_many_arguments)]
pub fn cmd_overall_assessment_compose(
    project_dir: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    selected_ids: &str,
    thinking_enabled: bool,
) {
    let task_id = "overall-assessment-compose";
    let proj_path = Path::new(project_dir);
    let out_dir = proj_path.join("outputs").join("final").join("_data");
    if let Err(e) = fs::create_dir_all(&out_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create output dir: {}", e));
    }
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("MISSING_API_KEY", "No API key provided.");
    };

    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot})
    );
    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "load_candidates", "percent": 20, "slot": slot})
    );

    let candidates_path = out_dir.join("overall_assessment_candidates.json");
    if !candidates_path.is_file() {
        emit::fail(
            "NO_CANDIDATES",
            "overall_assessment_candidates.json not found. Run overall-assessment-candidates first.",
        );
    }
    let Some(candidates_data) = read_json_optional(&candidates_path) else {
        emit::fail("READ_ERROR", "Failed to read or parse overall_assessment_candidates.json");
    };

    let selection_path = out_dir.join("overall_assessment_selection.json");
    let id_list: Vec<String> = if !selected_ids.trim().is_empty() {
        selected_ids
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    } else if selection_path.is_file() {
        let Some(sel) = read_json_optional(&selection_path) else {
            emit::fail(
                "READ_ERROR",
                "Failed to read or parse overall_assessment_selection.json",
            );
        };
        sel.get("selected_ids")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
            .unwrap_or_default()
    } else {
        let mut ids = Vec::new();
        if let Some(sections) = candidates_data.get("sections").and_then(|v| v.as_object()) {
            for s in sections.values() {
                if let Some(cands) = s.get("candidates").and_then(|v| v.as_array()) {
                    for c in cands {
                        if c.get("recommendation").and_then(|v| v.as_str()) == Some("high") {
                            if let Some(id) = c.get("id").and_then(|v| v.as_str()) {
                                ids.push(id.to_string());
                            }
                        }
                    }
                }
            }
        }
        ids
    };

    if id_list.is_empty() {
        emit::fail(
            "NO_SELECTED_CANDIDATES",
            "No candidates selected. Provide --selected-ids or ensure the selection file has selected_ids.",
        );
    }

    let mut filtered_map = serde_json::Map::new();
    if let Some(sections) = candidates_data.get("sections").and_then(|v| v.as_object()) {
        for (sk, s) in sections {
            let filtered: Vec<Value> = s
                .get("candidates")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter(|c| {
                            c.get("id")
                                .and_then(|v| v.as_str())
                                .is_some_and(|id| id_list.iter().any(|x| x == id))
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            if !filtered.is_empty() {
                filtered_map.insert(
                    sk.clone(),
                    json!({
                        "label_ja": s.get("label_ja").and_then(|v| v.as_str()).unwrap_or(sk),
                        "label_en": s.get("label_en").and_then(|v| v.as_str()).unwrap_or(sk),
                        "candidates": filtered,
                    }),
                );
            }
        }
    }
    let selected_json = serde_json::to_string_pretty(&Value::Object(filtered_map)).unwrap_or_default();
    let abstract_text = fs::read_to_string(proj_path.join("sections").join("abstract.txt")).ok();
    let free_text = fs::read_to_string(out_dir.join("free_text.md")).ok();

    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "building_prompt", "percent": 30, "slot": slot})
    );
    let msgs = crate::llm_prompts::build_overall_assessment_compose_messages(
        &selected_json,
        abstract_text.as_deref(),
        free_text.as_deref(),
    );
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);

    println!(
        "{}",
        json!({
            "event": "progress",
            "task": task_id,
            "step": "composing_en",
            "percent": 40,
            "slot": slot,
            "model": model,
            "provider": provider,
        })
    );
    let (max_tok, timeout_sec) = if thinking_enabled {
        (16_384u64, 300u64)
    } else {
        (8_192u64, 120u64)
    };
    let res = chat_completion(&prov, &msgs, max_tok, Some(0.3), timeout_sec, thinking_enabled);
    if !res.ok {
        emit::fail(
            "LLM_CALL_FAILED",
            &format!(
                "English composition failed: {}",
                res.error.as_deref().unwrap_or("Unknown error")
            ),
        );
    }
    let raw = res.content.as_deref().unwrap_or("");
    let Some(parsed) = parse_llm_json(raw) else {
        let preview = if raw.is_empty() {
            "(content empty)".to_string()
        } else {
            truncate_chars(raw, 500).to_string()
        };
        emit::fail(
            "PARSE_ERROR",
            &format!("Failed to parse LLM response as JSON. Raw content (first 500 chars): {}", preview),
        );
    };
    let assessment_en = parsed
        .get("assessment_en")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let summary_en = parsed
        .get("summary_en")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if assessment_en.is_empty() {
        emit::fail("EMPTY_ASSESSMENT", "LLM returned empty English assessment.");
    }

    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "translating_ja", "percent": 70, "slot": slot})
    );
    let tmsgs = crate::llm_prompts::build_overall_assessment_translate_messages(&assessment_en);
    let tres = chat_completion(&prov, &tmsgs, max_tok.min(8192), Some(0.0), 120, false);
    let (assessment_ja, summary_ja, translate_model) = if tres.ok {
        let ja = tres.content.as_deref().unwrap_or("").trim().to_string();
        let sj = truncate_chars(&ja, 300).to_string();
        (ja, sj, tres.model)
    } else {
        (String::new(), String::new(), None)
    };

    println!(
        "{}",
        json!({"event": "progress", "task": task_id, "step": "save", "percent": 90, "slot": slot})
    );
    let now = jst_now_iso();
    let md_content = format!(
        "# 全体所感\n\n{}\n\n---\n\n# General Impressions\n\n{}\n",
        assessment_ja, assessment_en
    );
    if let Err(e) = fs::write(out_dir.join("overall_assessment.md"), &md_content) {
        emit::fail("WRITE_ERROR", &format!("Failed to write overall_assessment.md: {}", e));
    }

    let json_data = json!({
        "assessment_en": assessment_en,
        "assessment_ja": assessment_ja,
        "summary_en": summary_en,
        "summary_ja": summary_ja,
        "generated_at": now,
        "model": res.model,
        "translate_model": translate_model,
        "selected_ids": id_list,
        "selected_count": id_list.len(),
    });
    if let Err(e) = fs::write(
        out_dir.join("overall_assessment.json"),
        serde_json::to_string_pretty(&json_data).unwrap_or_default(),
    ) {
        emit::fail("WRITE_ERROR", &format!("Failed to write overall_assessment.json: {}", e));
    }

    let proj_json = proj_path.join("project.json");
    if let Some(mut proj) = read_json_optional(&proj_json) {
        if let Some(obj) = proj.as_object_mut() {
            obj.insert("updated_at".to_string(), json!(now));
            let oa = obj.entry("overall_assessment").or_insert_with(|| json!({}));
            if let Some(oa_obj) = oa.as_object_mut() {
                oa_obj.insert("compose_at".to_string(), json!(now));
            }
        }
        if let Err(e) = fs::write(&proj_json, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
            emit::fail("WRITE_ERROR", &format!("Failed to update project.json: {}", e));
        }
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "model": res.model,
            "content": serde_json::to_string(&json_data).unwrap_or_default(),
            "assessment_length": assessment_en.chars().count() + assessment_ja.chars().count(),
            "selected_count": id_list.len(),
            "message": format!("Overall assessment composed from {} candidates.", id_list.len()),
        })
    );
}

#[allow(clippy::too_many_arguments)]
fn build_oa_candidates_prompt(
    abstract_text: Option<&str>,
    check_data: &[Value],
    novelty_summary: Option<&Value>,
    novelty_assessment: Option<&str>,
    journal_profile: Option<&Value>,
    volume: &str,
    section_key: Option<&str>,
    focus: &[String],
    novelty_achievement: Option<&str>,
    tone: &str,
) -> (String, String) {
    let vol_instr = match volume {
        "brief" => "ALL candidates must be a single short, simple sentence. Half a line.",
        "detailed" => "ALL candidates should be 2 short sentences (~1-2 lines). Be succinct.",
        _ => "ALL candidates should be 1-2 short sentences (~1 line). Keep it tight and focused.",
    };
    let is_focused = !focus.is_empty() && !(focus.len() == 1 && focus[0] == "general");

    let mut user_parts = Vec::new();
    user_parts.push("## Manuscript Abstract\n".to_string());
    if let Some(ab) = abstract_text.map(str::trim).filter(|s| !s.is_empty()) {
        if ab.chars().count() > 2_000 {
            user_parts.push(format!("{}\n...(truncated)", truncate_chars(ab, 2_000)));
        } else {
            user_parts.push(ab.to_string());
        }
    } else {
        user_parts.push("No abstract available.".to_string());
    }
    user_parts.push(String::new());

    if let Some(ns) = novelty_summary {
        user_parts.push("## Novelty Summary\n```json".to_string());
        user_parts.push(serde_json::to_string_pretty(ns).unwrap_or_default());
        user_parts.push("```\n".to_string());
    }
    if let Some(na) = novelty_assessment.map(str::trim).filter(|s| !s.is_empty()) {
        user_parts.push("## Novelty Assessment\n".to_string());
        if na.chars().count() > 4_000 {
            user_parts.push(format!("{}\n...(truncated)", truncate_chars(na, 4_000)));
        } else {
            user_parts.push(na.to_string());
        }
        user_parts.push(String::new());
    }
    if matches!(section_key, Some("novelty_theme" | "achievements")) {
        if let Some(ach) = novelty_achievement.map(str::trim).filter(|s| !s.is_empty()) {
            user_parts.push("## Novelty Achievement Evaluation (新規性達成度)\n".to_string());
            if ach.chars().count() > 4_000 {
                user_parts.push(format!("{}\n...(truncated)", truncate_chars(ach, 4_000)));
            } else {
                user_parts.push(ach.to_string());
            }
            user_parts.push(String::new());
        }
    }
    if let Some(jp) = journal_profile {
        user_parts.push("## Target Journal Profile\n".to_string());
        user_parts.push(format!(
            "- Journal: {}",
            jp.get("journal_name").and_then(|v| v.as_str()).unwrap_or("Unknown")
        ));
        if let Some(rp) = jp.get("review_policy").and_then(|v| v.as_object()) {
            if let Some(nr) = rp.get("novelty_requirement").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                user_parts.push(format!("**Official novelty policy**: {}", nr));
            }
            if let Some(rg) = rp.get("reviewer_guidance").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                user_parts.push(format!("**Reviewer guidance**: {}", rg));
            }
        }
        if let Some(pc) = jp.get("publication_criteria").and_then(|v| v.as_object()) {
            user_parts.push("**Publication criteria**:".to_string());
            for (k, v) in pc {
                user_parts.push(format!("- {}: {}", k, v));
            }
        }
        user_parts.push(String::new());
    }

    user_parts.push("## Per-Check Summaries and Key Findings\n".to_string());
    for cd in check_data {
        let label = cd.get("label_ja").and_then(|v| v.as_str()).unwrap_or("");
        let cname = cd.get("check_name").and_then(|v| v.as_str()).unwrap_or("");
        user_parts.push(format!("### {} ({})", label, cname));
        user_parts.push(format!(
            "**Summary**: {}",
            cd.get("summary").and_then(|v| v.as_str()).unwrap_or("No summary available.")
        ));
        user_parts.push(format!(
            "**Stats**: {} findings total ({} major, {} minor)",
            cd.get("total").and_then(|v| v.as_u64()).unwrap_or(0),
            cd.get("major").and_then(|v| v.as_u64()).unwrap_or(0),
            cd.get("minor").and_then(|v| v.as_u64()).unwrap_or(0),
        ));
        if !(is_focused && tone == "positive") {
            if let Some(kfs) = cd.get("key_findings").and_then(|v| v.as_array()) {
                if !kfs.is_empty() {
                    user_parts.push(if is_focused && tone == "negative" {
                        "**Critical problems to emphasize:**".to_string()
                    } else {
                        "**Major findings (high confidence):**".to_string()
                    });
                    for kf in kfs {
                        let cat = kf.get("category").and_then(|v| v.as_str()).unwrap_or("");
                        let sec = kf.get("section").and_then(|v| v.as_str()).unwrap_or("N/A");
                        let iss = kf.get("issue").and_then(|v| v.as_str()).unwrap_or("");
                        let cid = kf.get("comment_id").and_then(|v| v.as_str()).unwrap_or("");
                        let pref = if cat.is_empty() { String::new() } else { format!("[{}] ", cat) };
                        let suf = if cid.is_empty() { String::new() } else { format!(" (ID: {})", cid) };
                        user_parts.push(format!("- {}{}: {}{}", pref, sec, iss, suf));
                    }
                }
            }
        }
        user_parts.push(String::new());
    }

    let system_prompt = if let Some(sec) = section_key {
        let (label_ja, label_en) = match sec {
            "novelty_theme" => ("新規性", "Novelty"),
            "journal_fit" => ("適合性", "Journal Fit"),
            "achievements" => ("達成点", "Achieved Points"),
            _ => ("問題点", "Key Issues"),
        };
        let lang_instr = if is_focused {
            "Write ONLY in English. Set text_ja to empty string \"\" — a separate translation step will fill it."
        } else {
            "Write BOTH English and Japanese text."
        };
        let tone_instr = match tone {
            "positive" => "List ONLY positive/strong points.",
            "mild_positive" => "List mildly positive aspects.",
            "mild_negative" => "List mildly negative or questionable points.",
            "negative" => "List ONLY problems, weaknesses, limitations, and shortcomings.",
            _ => "List neutral, factual observations.",
        };
        let focus_note = if is_focused {
            format!("Focus: {}. Generate 3-5 plain factual observation candidates.", focus.join(", "))
        } else if matches!(sec, "achievements" | "key_issues") {
            "Generate exactly 5 candidates with distinct length×emphasis combinations, each including \"style\": {\"ja\": \"...\", \"en\": \"...\"}.".to_string()
        } else {
            format!("Regenerate ONLY the '{}' section.", sec)
        };
        user_parts.push(format!("## Output Requirement\nRegenerate ONLY '{}'. Respond with ONLY valid JSON.", sec));
        format!(
            "You are an experienced manuscript check assistant. Regenerate candidates for the \"{label_ja} / {label_en}\" section of a pre-submission check overall assessment.\n\
{lang_instr}\nVolume: {vol_instr}\nTone filter ({tone}): {tone_instr}\n{focus_note}\n\
Respond ONLY with valid JSON: {{\"sections\":{{\"{sec}\":{{\"label_ja\":\"{label_ja}\",\"label_en\":\"{label_en}\",\"candidates\":[{{\"id\":\"{sec}_1\",\"text_ja\":\"...\",\"text_en\":\"...\",\"strength\":\"strong|moderate|cautious\",\"recommendation\":\"high|medium|low\"}}]}}}}}}"
        )
    } else {
        user_parts.push("## Output Format (REQUIRED)\nGenerate candidate blocks following the JSON schema above. Respond with ONLY the JSON object.".to_string());
        format!(
            "You are an experienced manuscript check assistant preparing candidate assessment blocks for FOUR sections of an overall assessment (全体所感): novelty_theme (3-5), journal_fit (2-3), achievements (exactly 5 with style {{ja,en}}), key_issues (exactly 5 with style {{ja,en}}).\n\
CRITICAL — Volume: {vol_instr}\n\
Use tentative, constructive, collegial language. For soundness-oriented journals, assess scientific validity and technical soundness rather than novelty.\n\
Respond ONLY with a valid JSON object containing top-level \"sections\" with keys novelty_theme, journal_fit, achievements, key_issues. Each section has label_ja, label_en, candidates (each with id, text_ja, text_en, strength, recommendation, and style for achievements/key_issues)."
        )
    };

    let mut user_msg = user_parts.join("\n");
    if user_msg.chars().count() > 80_000 {
        user_msg = format!("{}\n\n[Content truncated due to length]", truncate_chars(&user_msg, 80_000));
    }
    (system_prompt, user_msg)
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_overall_assessment_candidates(
    project_dir: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    temperature: f64,
    thinking_enabled: bool,
    volume: &str,
    section_key: Option<&str>,
    focus_keys: &[String],
    tone_key: &str,
) {
    let task_id = "overall-assessment-candidates";
    if !matches!(volume, "brief" | "standard" | "detailed") {
        emit::fail("INVALID_VOLUME", &format!("Unsupported volume: {}", volume));
    }
    if let Some(sec) = section_key {
        if !matches!(sec, "novelty_theme" | "journal_fit" | "achievements" | "key_issues") {
            emit::fail("INVALID_SECTION", &format!("Unsupported section: {}", sec));
        }
    }
    if !matches!(
        tone_key,
        "positive" | "mild_positive" | "neutral" | "mild_negative" | "negative"
    ) {
        emit::fail("INVALID_TONE", &format!("Unsupported tone: {}", tone_key));
    }
    for f in focus_keys {
        if !matches!(f.as_str(), "theme" | "data" | "analysis" | "writing" | "general") {
            emit::fail("INVALID_FOCUS", &format!("Unsupported focus: {}", f));
        }
    }
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("MISSING_API_KEY", "No API key provided.");
    };

    let proj_root = Path::new(project_dir);
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));

    let abstract_text = fs::read_to_string(proj_root.join("sections").join("abstract.txt"))
        .ok()
        .map(|s| s.trim().to_string());
    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_novelty", "percent": 10, "slot": slot}));
    let novelty_summary = read_json_optional(&proj_root.join("outputs").join("novelty").join("novelty_summary.json"));
    let novelty_assessment = fs::read_to_string(proj_root.join("outputs").join("novelty").join("novelty_assessment.md")).ok();
    let journal_profile = read_json_optional(&proj_root.join("journal_profile.json"));

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_checks", "percent": 20, "slot": slot}));
    let check_defs = [
        ("structure", "構成 (Structure)"),
        ("expression", "表現 (Expression)"),
        ("methods_stats", "方法・統計 (Methods & Statistics)"),
        ("logic_argument", "論理・主張 (Logic & Argument)"),
        ("figure_table", "図表 (Figures & Tables)"),
        ("ethics", "倫理・利益相反 (Ethics & COI)"),
    ];
    let mut check_data = Vec::new();
    for (cname, label_ja) in check_defs {
        let mp = proj_root.join("outputs").join(cname).join("merged.section.json");
        if !mp.is_file() {
            continue;
        }
        let Some(merged) = read_json_optional(&mp) else {
            emit::fail("READ_ERROR", &format!("Failed to parse {}", mp.display()));
        };
        let comments = merged.get("comments").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let total = comments.len();
        let major = comments.iter().filter(|c| c.get("severity").and_then(|v| v.as_str()) == Some("major")).count();
        let minor = total.saturating_sub(major);
        let key_findings: Vec<Value> = comments
            .iter()
            .filter(|c| {
                c.get("severity").and_then(|v| v.as_str()) == Some("major")
                    && c.get("confidence").and_then(|v| v.as_str()) == Some("high")
            })
            .map(|c| {
                json!({
                    "category": c.get("category").and_then(|v| v.as_str()).unwrap_or(""),
                    "section": c.get("location").and_then(|l| l.get("section")).and_then(|v| v.as_str()).unwrap_or("N/A"),
                    "issue": truncate_chars(c.get("issue").and_then(|v| v.as_str()).unwrap_or(""), 300),
                    "comment_id": c.get("comment_id").and_then(|v| v.as_str()).unwrap_or(""),
                })
            })
            .collect();
        check_data.push(json!({
            "check_name": cname,
            "label_ja": label_ja,
            "summary": merged.get("summary").and_then(|v| v.as_str()).unwrap_or("No summary available."),
            "total": total,
            "major": major,
            "minor": minor,
            "key_findings": key_findings,
        }));
    }
    if check_data.is_empty() {
        emit::fail(
            "NO_MERGED_DATA",
            "No merged.section.json files found. Run merge-section for at least one check type first.",
        );
    }

    let out_dir = proj_root.join("outputs").join("final").join("_data");
    let candidates_path = out_dir.join("overall_assessment_candidates.json");
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);

    if let Some(sec) = section_key {
        if !candidates_path.is_file() {
            emit::fail(
                "NO_CANDIDATES",
                "overall_assessment_candidates.json not found. Run without --section first to generate all candidates.",
            );
        }
        let Some(mut existing) = read_json_optional(&candidates_path) else {
            emit::fail("READ_ERROR", "Failed to parse overall_assessment_candidates.json");
        };
        println!("{}", json!({"event": "progress", "task": task_id, "step": "building_prompt", "percent": 40, "slot": slot, "section": sec}));
        let novelty_achievement = if matches!(sec, "novelty_theme" | "achievements") {
            fs::read_to_string(proj_root.join("outputs").join("novelty").join("novelty_achievement.md")).ok()
        } else {
            None
        };
        let (sys, usr) = build_oa_candidates_prompt(
            abstract_text.as_deref(),
            &check_data,
            novelty_summary.as_ref(),
            novelty_assessment.as_deref(),
            journal_profile.as_ref(),
            volume,
            Some(sec),
            focus_keys,
            novelty_achievement.as_deref(),
            tone_key,
        );
        println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 60, "slot": slot, "model": model, "provider": provider, "section": sec}));
        let res = chat_completion(
            &prov,
            &[json!({"role": "system", "content": sys}), json!({"role": "user", "content": usr})],
            4_096,
            Some(temperature),
            120,
            false,
        );
        if !res.ok {
            emit::fail("LLM_CALL_FAILED", &format!("LLM call failed: {}", res.error.as_deref().unwrap_or("Unknown error")));
        }
        println!("{}", json!({"event": "progress", "task": task_id, "step": "parsing", "percent": 80, "slot": slot, "latency_ms": res.latency_ms}));
        let Some(parsed) = parse_llm_json(res.content.as_deref().unwrap_or("")) else {
            let preview = truncate_chars(res.content.as_deref().unwrap_or("(content empty)"), 500);
            emit::fail("PARSE_ERROR", &format!("Failed to parse LLM response as JSON. Raw content (first 500 chars): {}", preview));
        };
        let Some(mut new_sec) = parsed.get("sections").and_then(|s| s.get(sec)).cloned() else {
            emit::fail("INVALID_RESPONSE", &format!("LLM response missing section '{}'.", sec));
        };

        let is_focused = !focus_keys.is_empty() && !(focus_keys.len() == 1 && focus_keys[0] == "general");
        if is_focused {
            println!("{}", json!({"event": "progress", "task": task_id, "step": "translating", "percent": 70, "slot": slot, "section": sec}));
            if let Some(cands) = new_sec.get_mut("candidates").and_then(|v| v.as_array_mut()) {
                for c in cands {
                    let en = c.get("text_en").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let ja_empty = c.get("text_ja").and_then(|v| v.as_str()).unwrap_or("").trim().is_empty();
                    if !en.is_empty() && ja_empty {
                        let tr = chat_completion(
                            &prov,
                            &[
                                json!({"role": "system", "content": "Translate the English peer-review observation into natural, concise academic Japanese. Output ONLY the Japanese translation."}),
                                json!({"role": "user", "content": en}),
                            ],
                            1_024,
                            Some(0.0),
                            60,
                            false,
                        );
                        if tr.ok {
                            let ja = tr.content.as_deref().unwrap_or("").trim().to_string();
                            if let Some(co) = c.as_object_mut() {
                                co.insert("text_ja".to_string(), json!(ja));
                            }
                        }
                    }
                }
            }
        }

        let now = jst_now_iso();
        if let Some(ex_obj) = existing.as_object_mut() {
            let secs = ex_obj.entry("sections").or_insert_with(|| json!({}));
            if let Some(secs_obj) = secs.as_object_mut() {
                let new_cands = new_sec.get("candidates").and_then(|v| v.as_array()).cloned().unwrap_or_default();
                if !new_cands.is_empty() {
                    let mut old_sec = secs_obj.get(sec).cloned().unwrap_or_else(|| json!({}));
                    let mut old_cands = old_sec.get("candidates").and_then(|v| v.as_array()).cloned().unwrap_or_default();
                    let mut ids: std::collections::HashSet<String> = old_cands
                        .iter()
                        .filter_map(|c| c.get("id").and_then(|v| v.as_str()).map(str::to_string))
                        .collect();
                    for mut c in new_cands {
                        let base_id = c
                            .get("id")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or(&format!("{}_focused", sec))
                            .to_string();
                        let mut uid = base_id.clone();
                        let mut suffix = 1usize;
                        while ids.contains(&uid) {
                            suffix += 1;
                            uid = format!("{}_{}", base_id, suffix);
                        }
                        if let Some(co) = c.as_object_mut() {
                            co.insert("id".to_string(), json!(uid));
                        }
                        ids.insert(uid);
                        old_cands.push(c);
                    }
                    if let Some(oso) = old_sec.as_object_mut() {
                        oso.insert("candidates".to_string(), Value::Array(old_cands));
                    }
                    secs_obj.insert(sec.to_string(), old_sec);
                } else {
                    secs_obj.insert(sec.to_string(), new_sec);
                }
            }
            ex_obj.insert("generated_at".to_string(), json!(now));
            ex_obj.insert("model".to_string(), json!(res.model));
        }
        if let Err(e) = fs::write(&candidates_path, serde_json::to_string_pretty(&existing).unwrap_or_default()) {
            emit::fail("WRITE_ERROR", &format!("Failed to write overall_assessment_candidates.json: {}", e));
        }
        let proj_json = proj_root.join("project.json");
        if let Some(mut proj) = read_json_optional(&proj_json) {
            if let Some(obj) = proj.as_object_mut() {
                obj.insert("updated_at".to_string(), json!(now));
                let oa = obj.entry("overall_assessment").or_insert_with(|| json!({}));
                if let Some(oao) = oa.as_object_mut() {
                    oao.insert("candidates_at".to_string(), json!(now));
                }
            }
            let _ = fs::write(&proj_json, serde_json::to_string_pretty(&proj).unwrap_or_default());
        }
        println!(
            "{}",
            json!({
                "event": "done",
                "task": task_id,
                "section": sec,
                "slot": slot,
                "model": res.model,
                "message": format!("Section '{}' regenerated and merged.", sec),
            })
        );
        return;
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "building_prompt", "percent": 40, "slot": slot}));
    let (sys, usr) = build_oa_candidates_prompt(
        abstract_text.as_deref(),
        &check_data,
        novelty_summary.as_ref(),
        novelty_assessment.as_deref(),
        journal_profile.as_ref(),
        volume,
        None,
        &[],
        None,
        tone_key,
    );
    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 60, "slot": slot, "model": model, "provider": provider}));
    let (max_tok, timeout_sec) = if thinking_enabled { (16_384u64, 300u64) } else { (8_192u64, 120u64) };
    let res = chat_completion(
        &prov,
        &[json!({"role": "system", "content": sys}), json!({"role": "user", "content": usr})],
        max_tok,
        Some(temperature),
        timeout_sec,
        thinking_enabled,
    );
    if !res.ok {
        emit::fail("LLM_CALL_FAILED", &format!("LLM call failed: {}", res.error.as_deref().unwrap_or("Unknown error")));
    }
    println!("{}", json!({"event": "progress", "task": task_id, "step": "parsing", "percent": 80, "slot": slot, "latency_ms": res.latency_ms}));
    let Some(parsed) = parse_llm_json(res.content.as_deref().unwrap_or("")) else {
        let preview = truncate_chars(res.content.as_deref().unwrap_or("(content empty)"), 500);
        emit::fail("PARSE_ERROR", &format!("Failed to parse LLM response as JSON. Raw content (first 500 chars): {}", preview));
    };
    let Some(sections) = parsed.get("sections").cloned() else {
        emit::fail("INVALID_RESPONSE", "LLM response missing 'sections' key.");
    };

    if let Err(e) = fs::create_dir_all(&out_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create output dir: {}", e));
    }
    let now = jst_now_iso();
    let output_data = json!({
        "generated_at": now,
        "model": res.model,
        "sections": sections,
    });
    if let Err(e) = fs::write(&candidates_path, serde_json::to_string_pretty(&output_data).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to write overall_assessment_candidates.json: {}", e));
    }

    let mut selected_ids = Vec::new();
    if let Some(secs_map) = sections.as_object() {
        for sec_val in secs_map.values() {
            if let Some(cands) = sec_val.get("candidates").and_then(|v| v.as_array()) {
                for c in cands {
                    if c.get("recommendation").and_then(|v| v.as_str()) == Some("high") {
                        if let Some(id) = c.get("id").and_then(|v| v.as_str()) {
                            selected_ids.push(json!(id));
                        }
                    }
                }
            }
        }
    }
    if let Err(e) = fs::write(
        out_dir.join("overall_assessment_selection.json"),
        serde_json::to_string_pretty(&json!({"selected_ids": selected_ids})).unwrap_or_default(),
    ) {
        emit::fail("WRITE_ERROR", &format!("Failed to write overall_assessment_selection.json: {}", e));
    }

    let proj_json = proj_root.join("project.json");
    if let Some(mut proj) = read_json_optional(&proj_json) {
        if let Some(obj) = proj.as_object_mut() {
            obj.insert("updated_at".to_string(), json!(now));
            let oa = obj.entry("overall_assessment").or_insert_with(|| json!({}));
            if let Some(oao) = oa.as_object_mut() {
                oao.insert("candidates_at".to_string(), json!(now));
            }
        }
        let _ = fs::write(&proj_json, serde_json::to_string_pretty(&proj).unwrap_or_default());
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "model": res.model,
            "section_count": sections.as_object().map(|m| m.len()).unwrap_or(0),
            "selected_count": selected_ids.len(),
            "message": "Overall assessment candidates generated.",
        })
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_verdict_only_strips_existing_detail() {
        let raw = "## Verdict\r\n\r\n**Verdict: Minor Revision**\r\n\r\n## Reasoning\r\nOld reasoning";
        assert_eq!(
            extract_verdict_only(raw),
            "## Verdict\n\n**Verdict: Minor Revision**"
        );
    }

    #[test]
    fn test_parse_bilingual_verdict_both_orders() {
        let raw = "# 投稿準備状況\n\n軽微な修正\n\n---\n\n# Submission Readiness\n\n## Verdict\n\n**Verdict: Minor Revision**\n\n## Reasoning\nGood.";
        let (jh, jb, eh, eb) = parse_bilingual_verdict(raw);
        assert_eq!(jh, "# 投稿準備状況");
        assert_eq!(jb, "軽微な修正");
        assert_eq!(eh, "# Submission Readiness");
        assert!(eb.contains("## Verdict"));
    }
}
