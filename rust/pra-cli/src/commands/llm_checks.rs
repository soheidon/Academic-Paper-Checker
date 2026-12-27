//! LLM-backed review, connection test, translation, and analysis commands.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use chrono::{FixedOffset, Utc};
use serde_json::{json, Value};

use crate::docx_reader;
use crate::emit;
use crate::json_repair::parse_llm_json;
use crate::llm_client::{
    chat_completion, log_llm_call, resolve_llm_api_key, save_failed_response, test_connection,
    LlmProvider, LlmResponse,
};
use crate::llm_prompts::{
    build_ethics_check_messages, build_expression_check_messages,
    build_figure_table_check_messages, build_logic_argument_check_messages,
    build_methods_stats_check_messages, build_structure_check_messages,
    get_provider_system_hints, truncate_chars,
};
use crate::section_normalizer::normalize_sections;

const VALID_CHECKS: &[&str] = &[
    "structure",
    "expression",
    "methods_stats",
    "logic_argument",
    "figure_table",
    "ethics",
];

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

fn call_with_timeout_retry(
    prov: &LlmProvider,
    messages: &[Value],
    max_tokens: u64,
    temperature: Option<f64>,
    timeout_seconds: u64,
    thinking_enabled: bool,
    check_name: &str,
    slot: &str,
    retry_label: &str,
) -> LlmResponse {
    let mut last = chat_completion(
        prov,
        messages,
        max_tokens,
        temperature,
        timeout_seconds,
        thinking_enabled,
    );
    if !last.ok {
        let err_low = last.error.as_deref().unwrap_or("").to_lowercase();
        if err_low.contains("timeout") || err_low.contains("timed out") {
            println!(
                "{}",
                json!({
                    "event": "progress",
                    "task": "run-check",
                    "step": "retrying",
                    "percent": 60,
                    "check": check_name,
                    "slot": slot,
                    "message": retry_label,
                })
            );
            last = chat_completion(
                prov,
                messages,
                max_tokens,
                temperature,
                timeout_seconds,
                thinking_enabled,
            );
        }
    }
    last
}

/// `test-llm`: Test connection to an OpenAI-compatible LLM endpoint.
#[allow(clippy::too_many_arguments)]
pub fn cmd_test_llm(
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
            "NO_API_KEY",
            &format!(
                "No API key provided. Use --api-key, --api-key-env, or set PRA_LLM_KEY_{} environment variable.",
                slot.to_uppercase()
            ),
        );
    };

    println!(
        "{}",
        json!({
            "event": "progress",
            "task": "test-llm",
            "step": "connect",
            "percent": 30,
            "slot": slot,
            "provider": provider,
            "model": model,
            "thinking_enabled": thinking_enabled,
        })
    );

    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let result = test_connection(&prov, thinking_enabled, temperature);

    if result.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        let has_reasoning = result
            .get("reasoning_content")
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.is_empty());
        println!(
            "{}",
            json!({
                "event": "done",
                "task": "test-llm",
                "slot": slot,
                "model": result.get("model"),
                "latency_ms": result.get("latency_ms"),
                "response_sample": result.get("response_sample"),
                "reasoning_content_present": has_reasoning,
                "message": format!("Connection to {} ({}) successful.", slot, model),
            })
        );
    } else {
        println!(
            "{}",
            json!({
                "event": "error",
                "task": "test-llm",
                "slot": slot,
                "code": "LLM_CONNECTION_FAILED",
                "message": result.get("error").and_then(|v| v.as_str()).unwrap_or("Unknown error"),
                "latency_ms": result.get("latency_ms"),
            })
        );
        std::process::exit(1);
    }
}

/// `run-check`: Run an LLM review check on the manuscript.
#[allow(clippy::too_many_arguments)]
pub fn cmd_run_check(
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
    println!(
        "{}",
        json!({
            "event": "progress",
            "task": "run-check",
            "step": "validate",
            "percent": 0,
            "check": check_name,
            "slot": slot,
        })
    );

    if !VALID_CHECKS.contains(&check_name) {
        emit::fail(
            "CHECK_NOT_IMPLEMENTED",
            &format!(
                "Check '{}' is not implemented. Available: {}",
                check_name,
                VALID_CHECKS.join(", ")
            ),
        );
    }

    let proj_path = Path::new(project_dir);
    let proj_json_path = proj_path.join("project.json");
    if !proj_json_path.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }

    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail(
            "NO_API_KEY",
            &format!(
                "No API key provided. Use --api-key, --api-key-env, or set PRA_LLM_KEY_{} environment variable.",
                slot.to_uppercase()
            ),
        );
    };
    let key_info = "key=provided";

    println!(
        "{}",
        json!({
            "event": "progress",
            "task": "run-check",
            "step": "load_inputs",
            "percent": 20,
            "check": check_name,
            "slot": slot,
        })
    );

    let manuscript_path = proj_path.join("manuscript_full.json");
    if !manuscript_path.is_file() {
        emit::fail(
            "NO_MANUSCRIPT_JSON",
            "manuscript_full.json not found. Run preprocess-docx first.",
        );
    }
    let manuscript_data: Value = match read_json_optional(&manuscript_path) {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to read or parse manuscript_full.json"),
    };

    let sections_dir = proj_path.join("sections");
    let section_map = read_json_optional(&sections_dir.join("section_map.json"));

    let mut section_texts: BTreeMap<String, String> = BTreeMap::new();
    for name in [
        "abstract",
        "introduction",
        "aim_objective",
        "methods",
        "results",
        "discussion",
        "conclusion",
    ] {
        let p = sections_dir.join(format!("{}.txt", name));
        let content = fs::read_to_string(&p)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Some(c) = content {
            section_texts.insert(name.to_string(), c);
        } else if let Some(smap) = section_map.as_ref() {
            if let Some(sec_entry) = smap
                .get("sections")
                .and_then(|v| v.as_array())
                .and_then(|arr| {
                    arr.iter()
                        .find(|s| s.get("name").and_then(|v| v.as_str()) == Some(name))
                })
            {
                if sec_entry.get("has_subsections").and_then(|v| v.as_bool()) == Some(true) {
                    if let Some(rel) = sec_entry.get("aggregated_text_path").and_then(|v| v.as_str()) {
                        let abs = proj_path.join(rel);
                        if let Ok(agg) = fs::read_to_string(&abs) {
                            let trimmed = agg.trim();
                            if !trimmed.is_empty() {
                                section_texts.insert(name.to_string(), trimmed.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    let journal_profile = read_json_optional(&proj_path.join("journal_profile.json"));

    let novelty_dir = proj_path.join("outputs").join("novelty");
    let novelty_summary = read_json_optional(&novelty_dir.join("novelty_summary.json"));
    let novelty_assessment = fs::read_to_string(novelty_dir.join("novelty_assessment.md")).ok();
    let novelty_data = novelty_summary
        .as_ref()
        .map(|s| (s, novelty_assessment.as_deref()));

    let methods_stats_context = if check_name == "logic_argument" {
        read_json_optional(
            &proj_path
                .join("outputs")
                .join("methods_stats")
                .join("merged.section.json"),
        )
        .and_then(|ms_merged| {
            let comments = ms_merged.get("comments")?.as_array()?;
            if comments.is_empty() {
                return None;
            }
            let lines: Vec<String> = comments
                .iter()
                .map(|c| {
                    let sev = c
                        .get("severity")
                        .and_then(|v| v.as_str())
                        .unwrap_or("minor")
                        .to_uppercase();
                    let cat = c.get("category").and_then(|v| v.as_str()).unwrap_or("");
                    let iss = c.get("issue").and_then(|v| v.as_str()).unwrap_or("");
                    let sec = c
                        .get("location")
                        .and_then(|l| l.get("section"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let mut parts = vec![format!("- [{}]", sev)];
                    if !cat.is_empty() {
                        parts.push(format!("({})", cat));
                    }
                    if !sec.is_empty() {
                        parts.push(format!("@{}", sec));
                    }
                    parts.push(iss.to_string());
                    parts.join(" ")
                })
                .collect();
            let mut ctx = lines.join("\n");
            if ctx.chars().count() > 5000 {
                ctx = format!("{}\n...(truncated)", truncate_chars(&ctx, 5000));
            }
            Some(ctx)
        })
    } else {
        None
    };

    let normalized_sections = section_map
        .as_ref()
        .map(|sm| normalize_sections(sm, journal_profile.as_ref()));

    let supplemental_texts = if check_name == "figure_table" {
        let supp_dir = proj_path.join("source").join("supplemental");
        if supp_dir.is_dir() {
            let mut map = BTreeMap::new();
            if let Ok(entries) = fs::read_dir(&supp_dir) {
                for entry in entries.flatten() {
                    let fpath = entry.path();
                    if !fpath.is_file() {
                        continue;
                    }
                    let fname = entry.file_name().to_string_lossy().to_string();
                    let ext = fpath
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_lowercase();
                    let size_kb = entry.metadata().map(|m| m.len() / 1024).unwrap_or(0);
                    let text = if ext == "docx" {
                        match docx_reader::extract_docx_text(&fpath) {
                            Ok(doc) => doc
                                .paragraphs
                                .iter()
                                .map(|p| p.text.as_str())
                                .collect::<Vec<_>>()
                                .join("\n"),
                            Err(_) => format!("[Error extracting text from {}]", fname),
                        }
                    } else if ext == "pdf" {
                        match crate::pdf_lines::extract_pdf_text(&fpath) {
                            Ok(txt) if !txt.trim().is_empty() => txt,
                            Ok(_) => format!("[PDF file: {} ({} KB) — no extractable text]", fname, size_kb),
                            Err(e) => format!("[Error extracting PDF text from {}: {}]", fname, e),
                        }
                    } else if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "bmp" | "tiff" | "tif") {
                        format!(
                            "[Image file: {} ({} KB) — visual quality cannot be assessed from text alone]",
                            fname, size_kb
                        )
                    } else {
                        format!(
                            "[File: {} ({} KB, type: .{}) — text extraction not supported]",
                            fname, size_kb, ext
                        )
                    };
                    map.insert(fname, text);
                }
            }
            Some(map)
        } else {
            None
        }
    } else {
        None
    };

    if check_name == "ethics" {
        for name in [
            "conflict_of_interest",
            "funding",
            "acknowledgments",
            "author_contributions",
            "data_and_code_availability",
        ] {
            if !section_texts.contains_key(name) {
                let p = sections_dir.join(format!("{}.txt", name));
                if let Ok(raw) = fs::read_to_string(&p) {
                    let trimmed = raw.trim();
                    if !trimmed.is_empty() {
                        section_texts.insert(name.to_string(), trimmed.to_string());
                    }
                }
            }
        }
    }

    println!(
        "{}",
        json!({
            "event": "progress",
            "task": "run-check",
            "step": "building_prompt",
            "percent": 40,
            "check": check_name,
            "slot": slot,
        })
    );

    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let is_kimi = provider.to_lowercase().contains("kimi")
        || provider.to_lowercase().contains("moonshot")
        || base_url.to_lowercase().contains("moonshot.ai");
    let (timeout_secs, max_tokens) = if thinking_enabled || is_kimi {
        (900u64, 24_576u64)
    } else {
        (600u64, 16_384u64)
    };
    let provider_hints = get_provider_system_hints(provider);

    let (parsed, final_res): (Value, LlmResponse) = if check_name == "expression" {
        let part_a_keys = ["abstract", "introduction", "aim_objective", "methods"];
        let part_b_keys = ["results", "discussion", "conclusion"];
        let part_a: BTreeMap<String, String> = section_texts
            .iter()
            .filter(|(k, _)| part_a_keys.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let part_b: BTreeMap<String, String> = section_texts
            .iter()
            .filter(|(k, _)| part_b_keys.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        let mut all_findings: Vec<Value> = Vec::new();
        let mut summary_parts: Vec<String> = Vec::new();
        let mut part_results: Vec<LlmResponse> = Vec::new();

        for (label, ptexts) in [("A", part_a), ("B", part_b)] {
            if ptexts.is_empty() {
                continue;
            }
            let keys_list: Vec<&String> = ptexts.keys().collect();
            println!(
                "{}",
                json!({
                    "event": "log",
                    "message": format!("  [split] expression Part {}: sections={:?}", label, keys_list)
                })
            );
            let mut msgs = build_expression_check_messages(&manuscript_data, &ptexts, section_map.as_ref());
            if !provider_hints.is_empty() {
                if let Some(sys) = msgs.get_mut(0).and_then(|m| m.get_mut("content")) {
                    *sys = json!(format!("{}{}", sys.as_str().unwrap_or(""), provider_hints));
                }
            }
            let res = call_with_timeout_retry(
                &prov,
                &msgs,
                max_tokens,
                temperature,
                timeout_secs,
                thinking_enabled,
                check_name,
                slot,
                &format!("Part {} timeout, retrying...", label),
            );
            if !res.ok {
                println!(
                    "{}",
                    json!({
                        "event": "log",
                        "message": format!("  [split] Part {} FAILED: {}", label, res.error.as_deref().unwrap_or("Unknown"))
                    })
                );
                continue;
            }
            let content = res.content.as_deref().unwrap_or("");
            let Some(pp) = parse_llm_json(content) else {
                save_failed_response(
                    proj_path,
                    &format!("{}_part{}", check_name, label),
                    slot,
                    model,
                    content,
                    res.usage.as_ref(),
                );
                continue;
            };
            if let Some(arr) = pp.get("findings").and_then(|v| v.as_array()) {
                for f in arr {
                    let mut item = f.clone();
                    if item.get("finding_id").is_none() {
                        if let Some(obj) = item.as_object_mut() {
                            obj.insert(
                                "finding_id".to_string(),
                                json!(format!("{}_{}_{:03}", check_name, slot, all_findings.len() + 1)),
                            );
                        }
                    }
                    all_findings.push(item);
                }
            }
            if let Some(s) = pp.get("summary").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                summary_parts.push(s.to_string());
            }
            part_results.push(res);
        }

        if all_findings.is_empty() && part_results.is_empty() {
            log_llm_call(
                proj_path,
                "run-check",
                slot,
                check_name,
                model,
                key_info,
                false,
                Some("LLM_INVALID_JSON"),
                None,
                None,
            );
            emit::fail(
                "LLM_INVALID_JSON",
                "Expression check: all split parts failed to produce valid JSON.",
            );
        }

        let total_latency: u64 = part_results.iter().map(|r| r.latency_ms).sum();
        let last_res = part_results.pop().unwrap_or(LlmResponse {
            ok: true,
            content: Some(String::new()),
            model: Some(model.to_string()),
            usage: None,
            error: None,
            latency_ms: total_latency,
            reasoning_content: None,
        });
        println!(
            "{}",
            json!({
                "event": "progress",
                "task": "run-check",
                "step": "parsing_response",
                "percent": 80,
                "check": check_name,
                "slot": slot,
                "latency_ms": total_latency,
                "usage": last_res.usage,
            })
        );
        (
            json!({
                "summary": summary_parts.join("\n\n"),
                "findings": all_findings,
            }),
            LlmResponse {
                latency_ms: total_latency,
                ..last_res
            },
        )
    } else {
        let mut messages = match check_name {
            "methods_stats" => build_methods_stats_check_messages(
                &manuscript_data,
                &section_texts,
                section_map.as_ref(),
                novelty_data,
            ),
            "logic_argument" => build_logic_argument_check_messages(
                &manuscript_data,
                &section_texts,
                section_map.as_ref(),
                novelty_data,
                methods_stats_context.as_deref(),
            ),
            "figure_table" => build_figure_table_check_messages(
                &manuscript_data,
                &section_texts,
                section_map.as_ref(),
                supplemental_texts.as_ref(),
            ),
            "ethics" => build_ethics_check_messages(
                &manuscript_data,
                &section_texts,
                section_map.as_ref(),
                journal_profile.as_ref(),
            ),
            _ => build_structure_check_messages(
                &manuscript_data,
                &section_texts,
                section_map.as_ref(),
                journal_profile.as_ref(),
                normalized_sections.as_ref(),
                novelty_data,
            ),
        };
        if !provider_hints.is_empty() {
            if let Some(sys) = messages.get_mut(0).and_then(|m| m.get_mut("content")) {
                *sys = json!(format!("{}{}", sys.as_str().unwrap_or(""), provider_hints));
            }
        }
        println!(
            "{}",
            json!({
                "event": "progress",
                "task": "run-check",
                "step": "calling_llm",
                "percent": 60,
                "check": check_name,
                "slot": slot,
                "model": model,
                "provider": provider,
            })
        );
        let res = call_with_timeout_retry(
            &prov,
            &messages,
            max_tokens,
            temperature,
            timeout_secs,
            thinking_enabled,
            check_name,
            slot,
            "Timeout, retrying (attempt 2/2)...",
        );
        if !res.ok {
            log_llm_call(
                proj_path,
                "run-check",
                slot,
                check_name,
                model,
                key_info,
                false,
                res.error.as_deref(),
                Some(res.latency_ms),
                None,
            );
            emit::fail(
                "LLM_CONNECTION_FAILED",
                &format!(
                    "LLM call failed for {}: {}",
                    slot,
                    res.error.as_deref().unwrap_or("Unknown error")
                ),
            );
        }
        println!(
            "{}",
            json!({
                "event": "progress",
                "task": "run-check",
                "step": "parsing_response",
                "percent": 80,
                "check": check_name,
                "slot": slot,
                "latency_ms": res.latency_ms,
                "usage": res.usage,
            })
        );
        let content = res.content.as_deref().unwrap_or("");
        let Some(pp) = parse_llm_json(content) else {
            log_llm_call(
                proj_path,
                "run-check",
                slot,
                check_name,
                model,
                key_info,
                false,
                Some("LLM_INVALID_JSON"),
                Some(res.latency_ms),
                None,
            );
            save_failed_response(proj_path, check_name, slot, model, content, res.usage.as_ref());
            emit::fail(
                "LLM_INVALID_JSON",
                "Failed to parse LLM response as JSON. The model may not have returned valid JSON.",
            );
        };
        (pp, res)
    };

    let now = jst_now_iso();
    let mut findings: Vec<Value> = parsed
        .get("findings")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    for (i, f) in findings.iter_mut().enumerate() {
        if f.get("finding_id").is_none() {
            if let Some(obj) = f.as_object_mut() {
                obj.insert(
                    "finding_id".to_string(),
                    json!(format!("{}_{}_{:03}", check_name, slot, i + 1)),
                );
            }
        }
    }

    let reasoning_tokens = final_res
        .usage
        .as_ref()
        .and_then(|u| u.get("completion_tokens_details"))
        .and_then(|d| d.get("reasoning_tokens"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    let output = json!({
        "check_name": check_name,
        "source": slot,
        "status": "done",
        "generated_at": now,
        "model": final_res.model,
        "thinking_enabled": thinking_enabled,
        "reasoning_tokens": reasoning_tokens,
        "summary": parsed.get("summary").and_then(|v| v.as_str()).unwrap_or(""),
        "findings": findings,
    });

    println!(
        "{}",
        json!({
            "event": "progress",
            "task": "run-check",
            "step": "save_output",
            "percent": 90,
            "check": check_name,
            "slot": slot,
        })
    );

    let out_dir = proj_path.join("outputs").join(check_name);
    if let Err(e) = fs::create_dir_all(&out_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create output dir: {}", e));
    }
    let out_path = out_dir.join(format!("{}.raw.json", slot));
    if let Err(e) = fs::write(&out_path, serde_json::to_string_pretty(&output).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", out_path.display(), e));
    }

    let status_path = proj_path.join("status").join("task_status.json");
    if let Some(mut ts) = read_json_optional(&status_path) {
        if let Some(obj) = ts.as_object_mut() {
            let checks = obj.entry("checks").or_insert_with(|| json!({}));
            if let Some(checks_obj) = checks.as_object_mut() {
                let entry = checks_obj.entry(check_name).or_insert_with(|| json!({}));
                if let Some(entry_obj) = entry.as_object_mut() {
                    entry_obj.insert(slot.to_string(), json!("done"));
                }
            }
        }
        if let Err(e) = fs::write(&status_path, serde_json::to_string_pretty(&ts).unwrap_or_default()) {
            emit::fail("WRITE_ERROR", &format!("Failed to update task_status.json: {}", e));
        }
    }

    log_llm_call(
        proj_path,
        "run-check",
        slot,
        check_name,
        model,
        key_info,
        true,
        None,
        Some(final_res.latency_ms),
        final_res.usage.as_ref(),
    );

    let mut proj = match read_json_optional(&proj_json_path) {
        Some(v) => v,
        None => emit::fail("READ_ERROR", "Failed to read or parse project.json"),
    };
    if let Some(obj) = proj.as_object_mut() {
        obj.insert("updated_at".to_string(), json!(now));
    }
    if let Err(e) = fs::write(&proj_json_path, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to update project.json: {}", e));
    }

    let finding_count = findings.len();
    let title_case = if let Some(first) = check_name.chars().next() {
        format!("{}{}", first.to_uppercase(), &check_name[first.len_utf8()..])
    } else {
        check_name.to_string()
    };
    println!(
        "{}",
        json!({
            "event": "done",
            "task": "run-check",
            "check": check_name,
            "slot": slot,
            "model": final_res.model,
            "finding_count": finding_count,
            "latency_ms": final_res.latency_ms,
            "message": format!("{} check complete ({} findings).", title_case, finding_count),
        })
    );
}
