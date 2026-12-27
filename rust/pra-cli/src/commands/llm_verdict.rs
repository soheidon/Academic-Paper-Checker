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
