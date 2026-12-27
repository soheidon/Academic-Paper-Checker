//! Phase 5D LLM-assisted journal profile & citation commands.
//!
//! Commands:
//! - `generate-journal-profile`
//! - `generate-llm-search-suggestions`
//! - `generate-llm-reference-flags`
//! - `repair-references-llm`
//! - `resolve-journals-llm`
//! - `search-references-llm`
//! - `search-single-reference-llm`

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::thread;
use std::time::Duration;

use chrono::{FixedOffset, Utc};
use regex::Regex;
use serde_json::{json, Map, Value};

use crate::emit;
use crate::json_repair::parse_llm_json;
use crate::llm_client::{chat_completion, resolve_llm_api_key, LlmProvider};
use crate::llm_prompts::truncate_chars;

fn jst_now_iso() -> String {
    let offset = FixedOffset::east_opt(9 * 3600).expect("valid JST offset");
    Utc::now().with_timezone(&offset).to_rfc3339()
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

fn read_json_opt(path: &Path) -> Option<Value> {
    if !path.is_file() {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_json(path: &Path, val: &Value) {
    if let Some(parent) = path.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            emit::fail("WRITE_ERROR", &format!("Failed to create {}: {}", parent.display(), e));
        }
    }
    let s = serde_json::to_string_pretty(val).unwrap_or_default();
    if let Err(e) = fs::write(path, s) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", path.display(), e));
    }
}

fn append_log(log_path: &Path, line: &str) {
    use std::io::Write;
    if let Some(parent) = log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(log_path) {
        let _ = f.write_all(line.as_bytes());
    }
}

fn touch_project_updated_at(proj_path: &Path) {
    if let Some(mut proj) = read_json_opt(proj_path) {
        if let Some(obj) = proj.as_object_mut() {
            obj.insert("updated_at".to_string(), json!(jst_now_iso()));
        }
        let _ = fs::write(proj_path, serde_json::to_string_pretty(&proj).unwrap_or_default());
    }
}

// ═════════════════════════════════════════════════════════════════════════════
// 1. generate-journal-profile
// ═════════════════════════════════════════════════════════════════════════════

fn default_journal_profile() -> Value {
    json!({
        "journal_name": "",
        "journal_url": "",
        "publisher": "",
        "article_type": "Article",
        "reference_style": {
            "style_name": "",
            "in_text_citation": "numeric",
            "reference_list_order": "order_of_appearance",
            "doi_required": "recommended_or_required_if_available",
            "url_access_date_required": null,
            "journal_title_style": "abbreviated_or_full",
            "example_reference": ""
        },
        "submission_guidelines": {
            "word_limit": null,
            "abstract_limit": null,
            "figure_table_limits": null,
            "supplementary_material_policy": "",
            "data_availability_policy": "",
            "ethics_policy": "",
            "conflict_of_interest_policy": "",
            "funding_statement_policy": "",
            "informed_consent_policy": "",
            "ethics_review_required": "unknown",
            "informed_consent_required": "unknown",
            "coi_disclosure_required": "unknown",
            "recommended_manuscript_structure": [],
            "section_order": "",
            "methods_position": "",
            "abstract_structure": "",
            "main_text_word_limit": null,
            "title_word_limit": null,
            "keyword_limit": null,
            "reference_limit": null,
            "display_item_limit": null,
            "figure_legend_limit": null,
            "line_numbers_recommended": null,
            "footnotes_allowed": null
        },
        "review_policy": {
            "novelty_requirement": "",
            "methodological_requirements": "",
            "statistical_reporting_expectations": "",
            "reporting_guidelines": [],
            "reviewer_guidance": "",
            "editorial_policy_summary": "",
            "technical_soundness_oriented": "unknown",
            "importance_significance_impact_assessed": "unknown",
            "niche_scope_allowed": "unknown",
            "negative_results_allowed": "unknown",
            "replication_allowed": "unknown",
            "main_review_questions": [],
            "claims_must_be_supported_by_data": "unknown",
            "methods_analysis_interpretation_focus": "unknown"
        },
        "publication_criteria": {
            "novelty_required": "unknown",
            "impact_required": "unknown",
            "significance_required": "unknown",
            "technical_soundness_focus": "unknown",
            "methodological_rigour_focus": "unknown",
            "statistical_rigour_focus": "unknown",
            "conclusion_supported_by_data_focus": "unknown",
            "ethical_robustness_focus": "unknown",
            "data_availability_focus": "unknown",
            "reproducibility_transparency_focus": "unknown"
        },
        "research_type_acceptance": {
            "accepts_incremental_research": "unknown",
            "accepts_confirmatory_research": "unknown",
            "accepts_replication": "unknown",
            "accepts_negative_or_null_results": "unknown",
            "accepts_niche_scope": "unknown",
            "accepts_multidisciplinary_work": "unknown"
        },
        "journal_position": {
            "multidisciplinary_mega_journal": "unknown",
            "broad_scope_journal": "unknown",
            "field_specific_high_impact_journal": "unknown",
            "clinical_high_impact_journal": "unknown",
            "society_journal": "unknown",
            "soundness_oriented_journal": "unknown",
            "selectivity_basis": "",
            "evaluation_axis_summary": "",
            "journal_position_summary": ""
        },
        "metrics": {
            "impact_factor": "",
            "impact_factor_year": "",
            "five_year_impact_factor": "",
            "five_year_impact_factor_year": "",
            "cite_score": "",
            "cite_score_year": "",
            "sjr": "",
            "sjr_year": "",
            "snip": "",
            "snip_year": "",
            "quartile": "",
            "category_rankings": "",
            "indexing": "",
            "acceptance_rate_if_available": ""
        },
        "submission_strategy": {
            "suitable_novelty_strategy": "",
            "suitable_framing_strategy": "",
            "unsuitable_claims": "",
            "claims_to_avoid": "",
            "reviewer_likely_concerns": "",
            "manuscript_strengths_to_emphasize": "",
            "manuscript_weaknesses_to_control": ""
        },
        "manuscript_structure": {
            "expected_section_order": [],
            "main_text_order": [],
            "front_matter_sections": [],
            "back_matter_sections": [],
            "section_aliases": {},
            "section_alias_rules": [],
            "requires_abstract": true,
            "allows_heading_variation": "unknown",
            "methods_position": "",
            "allows_conclusion_section": "unknown",
            "allows_research_highlights": "unknown",
            "allows_summary_instead_of_abstract": "unknown",
            "notes": ""
        },
        "sources": [],
        "notes": "",
        "source": "manual",
        "source_details": "",
        "updated_at": ""
    })
}

fn merge_defaults(target: &mut Map<String, Value>, defaults: &Map<String, Value>) {
    for (k, dv) in defaults {
        match target.get_mut(k) {
            None => {
                target.insert(k.clone(), dv.clone());
            }
            Some(Value::Object(tm)) => {
                if let Value::Object(dm) = dv {
                    merge_defaults(tm, dm);
                }
            }
            Some(_) => {}
        }
    }
}

fn apply_journal_profile_defaults(parsed: Value) -> Value {
    let defaults = default_journal_profile();
    match parsed {
        Value::Object(mut obj) => {
            if let Value::Object(def_map) = defaults {
                merge_defaults(&mut obj, &def_map);
            }
            Value::Object(obj)
        }
        _ => defaults,
    }
}

fn build_journal_profile_markdown(profile: &Value) -> String {
    let get_s = |obj: &Value, k: &str, fb: &str| -> String {
        match obj.get(k) {
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::Bool(b)) => b.to_string(),
            _ => fb.to_string(),
        }
    };
    let rs = profile.get("reference_style").unwrap_or(&Value::Null);
    let sg = profile.get("submission_guidelines").unwrap_or(&Value::Null);
    let rp = profile.get("review_policy").unwrap_or(&Value::Null);
    let pc = profile.get("publication_criteria").unwrap_or(&Value::Null);
    let rt = profile.get("research_type_acceptance").unwrap_or(&Value::Null);
    let jp = profile.get("journal_position").unwrap_or(&Value::Null);
    let mx = profile.get("metrics").unwrap_or(&Value::Null);
    let ss = profile.get("submission_strategy").unwrap_or(&Value::Null);

    let join_arr = |obj: &Value, k: &str| -> String {
        obj.get(k)
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "(not set)".to_string())
    };

    let mut lines = vec![
        format!("# Journal Profile: {}", get_s(profile, "journal_name", "(unknown)")),
        String::new(),
        format!("- **URL**: {}", get_s(profile, "journal_url", "(not set)")),
        format!("- **Publisher**: {}", get_s(profile, "publisher", "(not set)")),
        format!("- **Article Type**: {}", get_s(profile, "article_type", "Article")),
        format!("- **Source**: {}", get_s(profile, "source", "manual")),
        format!("- **Updated**: {}", get_s(profile, "updated_at", "")),
        String::new(),
        "## Reference Style".to_string(),
        String::new(),
        format!("- **Style Name**: {}", get_s(rs, "style_name", "(unknown)")),
        format!("- **In-text Citation**: {}", get_s(rs, "in_text_citation", "numeric")),
        format!("- **Reference List Order**: {}", get_s(rs, "reference_list_order", "order_of_appearance")),
        format!("- **DOI Required**: {}", get_s(rs, "doi_required", "unknown")),
        format!("- **URL Access Date Required**: {}", rs.get("url_access_date_required").map(|v| v.to_string()).unwrap_or_else(|| "null".to_string())),
        format!("- **Journal Title Style**: {}", get_s(rs, "journal_title_style", "unknown")),
        format!("- **Example Reference**:\n  ```\n  {}\n  ```", get_s(rs, "example_reference", "(not provided)")),
        String::new(),
        "## Submission Guidelines".to_string(),
        String::new(),
        format!("- **Word Limit**: {}", get_s(sg, "word_limit", "(not set)")),
        format!("- **Abstract Limit**: {}", get_s(sg, "abstract_limit", "(not set)")),
        format!("- **Figure/Table Limits**: {}", get_s(sg, "figure_table_limits", "(not set)")),
        String::new(),
        "### Manuscript Structure".to_string(),
        String::new(),
        format!("- **Recommended Structure**: {}", join_arr(sg, "recommended_manuscript_structure")),
        format!("- **Section Order**: {}", get_s(sg, "section_order", "(not set)")),
        format!("- **Methods Position**: {}", get_s(sg, "methods_position", "(not set)")),
        format!("- **Abstract Structure**: {}", get_s(sg, "abstract_structure", "(not set)")),
        String::new(),
        "### Policies".to_string(),
        String::new(),
        format!("- **Supplementary Material**: {}", get_s(sg, "supplementary_material_policy", "(not set)")),
        format!("- **Data Availability**: {}", get_s(sg, "data_availability_policy", "(not set)")),
        format!("- **Ethics**: {}", get_s(sg, "ethics_policy", "(not set)")),
        format!("- **Conflict of Interest**: {}", get_s(sg, "conflict_of_interest_policy", "(not set)")),
        format!("- **Funding Statement**: {}", get_s(sg, "funding_statement_policy", "(not set)")),
        String::new(),
        "## Review Policy".to_string(),
        String::new(),
        format!("- **Novelty Requirement**: {}", get_s(rp, "novelty_requirement", "(not set)")),
        format!("- **Methodological Requirements**: {}", get_s(rp, "methodological_requirements", "(not set)")),
        format!("- **Statistical Reporting**: {}", get_s(rp, "statistical_reporting_expectations", "(not set)")),
        format!("- **Reporting Guidelines**: {}", join_arr(rp, "reporting_guidelines")),
        format!("- **Technical Soundness Oriented**: {}", get_s(rp, "technical_soundness_oriented", "unknown")),
        format!("- **Importance/Significance/Impact Assessed**: {}", get_s(rp, "importance_significance_impact_assessed", "unknown")),
        format!("- **Reviewer Guidance**: {}", get_s(rp, "reviewer_guidance", "(not set)")),
        format!("- **Editorial Policy Summary**: {}", get_s(rp, "editorial_policy_summary", "(not set)")),
        String::new(),
        "## Publication Criteria / Evaluation Axis".to_string(),
        String::new(),
        format!("- **Novelty Required**: {}", get_s(pc, "novelty_required", "unknown")),
        format!("- **Impact Required**: {}", get_s(pc, "impact_required", "unknown")),
        format!("- **Significance Required**: {}", get_s(pc, "significance_required", "unknown")),
        format!("- **Technical Soundness Focus**: {}", get_s(pc, "technical_soundness_focus", "unknown")),
        format!("- **Methodological Rigour Focus**: {}", get_s(pc, "methodological_rigour_focus", "unknown")),
        format!("- **Statistical Rigour Focus**: {}", get_s(pc, "statistical_rigour_focus", "unknown")),
        format!("- **Conclusion-Supported-by-Data Focus**: {}", get_s(pc, "conclusion_supported_by_data_focus", "unknown")),
        String::new(),
        "## Research Type Acceptance".to_string(),
        String::new(),
        format!("- **Incremental Research**: {}", get_s(rt, "accepts_incremental_research", "unknown")),
        format!("- **Confirmatory Research**: {}", get_s(rt, "accepts_confirmatory_research", "unknown")),
        format!("- **Replication**: {}", get_s(rt, "accepts_replication", "unknown")),
        format!("- **Negative/Null Results**: {}", get_s(rt, "accepts_negative_or_null_results", "unknown")),
        format!("- **Niche Scope**: {}", get_s(rt, "accepts_niche_scope", "unknown")),
        format!("- **Multidisciplinary Work**: {}", get_s(rt, "accepts_multidisciplinary_work", "unknown")),
        String::new(),
        "## Journal Positioning".to_string(),
        String::new(),
        format!("- **Soundness-Oriented Journal**: {}", get_s(jp, "soundness_oriented_journal", "unknown")),
        format!("- **Selectivity Basis**: {}", get_s(jp, "selectivity_basis", "(not set)")),
        format!("- **Evaluation Axis**: {}", get_s(jp, "evaluation_axis_summary", "(not set)")),
        format!("- **Summary**: {}", get_s(jp, "journal_position_summary", "(not set)")),
        String::new(),
        "## Metrics".to_string(),
        String::new(),
        format!("- **Impact Factor**: {} ({})", get_s(mx, "impact_factor", "(not set)"), get_s(mx, "impact_factor_year", "year unknown")),
        format!("- **5-Year IF**: {} ({})", get_s(mx, "five_year_impact_factor", "(not set)"), get_s(mx, "five_year_impact_factor_year", "year unknown")),
        format!("- **CiteScore**: {} ({})", get_s(mx, "cite_score", "(not set)"), get_s(mx, "cite_score_year", "year unknown")),
        format!("- **Quartile**: {}", get_s(mx, "quartile", "(not set)")),
        String::new(),
        "## Submission Strategy".to_string(),
        String::new(),
        format!("- **Novelty Strategy**: {}", get_s(ss, "suitable_novelty_strategy", "(not set)")),
        format!("- **Framing Strategy**: {}", get_s(ss, "suitable_framing_strategy", "(not set)")),
        format!("- **Claims to Avoid**: {}", get_s(ss, "claims_to_avoid", "(not set)")),
        String::new(),
    ];

    if let Some(sources) = profile.get("sources").and_then(|v| v.as_array()) {
        if !sources.is_empty() {
            lines.push("## Sources".to_string());
            lines.push(String::new());
            for src in sources {
                lines.push(format!(
                    "- [{}]({}) — accessed {}",
                    get_s(src, "title", "Untitled"),
                    get_s(src, "url", ""),
                    get_s(src, "accessed_at", ""),
                ));
                let sum = get_s(src, "retrieved_text_summary", "");
                if !sum.is_empty() {
                    lines.push(format!("  {}", sum));
                }
            }
            lines.push(String::new());
        }
    }

    lines.push("## Notes".to_string());
    lines.push(String::new());
    lines.push(get_s(profile, "notes", "(none)"));
    lines.push(String::new());
    lines.join("\n")
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_generate_journal_profile(
    project_dir: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    journal_name: &str,
    journal_url: &str,
    article_type: &str,
) {
    let task_id = "generate-journal-profile";
    let proj_root = Path::new(project_dir);
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));
    let proj_path = proj_root.join("project.json");
    let mut proj = read_json_required(&proj_path, "NO_PROJECT", "project.json not found.");
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("NO_API_KEY", &format!("No API key provided. Use --api-key, --api-key-env, or set PRA_LLM_KEY_{} environment variable.", slot.to_uppercase()));
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 40, "slot": slot, "journal": if journal_name.is_empty() { "(not specified)" } else { journal_name }, "model": model}));
    let system_prompt = format!(
        r#"You are a scholarly publishing expert. Research the target journal and produce structured JSON covering submission guidelines, citation style, review policies, publication criteria, research type acceptance, journal positioning, metrics, submission strategy, manuscript structure, and sources.

IMPORTANT RULES:
- Only include information you are confident about. Use null, empty strings, or "unknown" for unknown fields.
- DO NOT fabricate or guess information.
- For ethics_review_required, informed_consent_required, coi_disclosure_required use: "required" | "not_required" | "varies" | "unknown".
- For sources, output an array of objects with url, title, accessed_at, retrieved_text_summary.
- Output ONLY valid JSON matching the schema below — no markdown, no code fences.

{}"#,
        serde_json::to_string_pretty(&default_journal_profile()).unwrap_or_default()
    );
    let user_prompt = format!(
        "Please research the following journal and fill in the JSON profile:\n\nJournal Name: {}\nJournal URL: {}\nArticle Type: {}\n\nProduce the JSON object now.",
        if journal_name.is_empty() { "(not provided — use best judgment)" } else { journal_name },
        if journal_url.is_empty() { "(not provided)" } else { journal_url },
        article_type,
    );
    let msgs = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": user_prompt}),
    ];
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let res = chat_completion(&prov, &msgs, 4_096, None, 60, false);
    if !res.ok || res.content.as_deref().unwrap_or("").is_empty() {
        emit::fail("LLM_EMPTY", "LLM returned empty response for journal profile.");
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "parsing", "percent": 70, "slot": slot}));
    let Some(parsed) = parse_llm_json(res.content.as_deref().unwrap_or("")) else {
        emit::fail("LLM_PARSE_FAILED", "Failed to parse LLM response as JSON. The model may have returned an unsupported format.");
    };
    let mut profile = apply_journal_profile_defaults(parsed);
    let now = jst_now_iso();
    if let Some(obj) = profile.as_object_mut() {
        obj.insert("source".to_string(), json!("llm"));
        obj.insert("source_details".to_string(), json!(format!("Generated via {} ({})", slot, model)));
        obj.insert("updated_at".to_string(), json!(now));
    }

    let json_path = proj_root.join("journal_profile.json");
    let md_path = proj_root.join("journal_profile_draft.md");
    write_json(&json_path, &profile);
    let md = build_journal_profile_markdown(&profile);
    if let Err(e) = fs::write(&md_path, md) {
        emit::fail("WRITE_ERROR", &format!("Failed to write journal_profile_draft.md: {}", e));
    }

    if let Some(obj) = proj.as_object_mut() {
        let jp = obj.entry("journal_profile").or_insert_with(|| json!({}));
        if let Some(jpo) = jp.as_object_mut() {
            jpo.insert("status".to_string(), json!("draft"));
            jpo.insert("generated_at".to_string(), json!(now));
        }
        obj.insert("updated_at".to_string(), json!(now));
    }
    write_json(&proj_path, &proj);

    let jname = profile
        .get("journal_name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(journal_name);
    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "journal": jname,
            "source": "llm",
            "saved_json": "journal_profile.json",
            "saved_md": "journal_profile_draft.md",
            "message": format!("Journal profile draft generated for '{}'.", jname),
        })
    );
}

// ═════════════════════════════════════════════════════════════════════════════
// 2. generate-llm-search-suggestions
// ═════════════════════════════════════════════════════════════════════════════

#[allow(clippy::too_many_arguments)]
pub fn cmd_generate_llm_search_suggestions(
    project_dir: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
) {
    let task_id = "generate-llm-search-suggestions";
    let proj_root = Path::new(project_dir);
    let resolved_key = resolve_llm_api_key(api_key, api_key_env, slot).unwrap_or_default();
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));
    let proj_path = proj_root.join("project.json");
    let mut proj = read_json_required(&proj_path, "NO_PROJECT", "project.json not found.");

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_inputs", "percent": 20, "slot": slot, "provider": provider, "model": model}));
    let citations_dir = proj_root.join("citations");
    let refs = read_json_required(
        &citations_dir.join("references_split.json"),
        "SEARCH_SUGGESTIONS_FAILED",
        "references_split.json not found. Run extract-citations first.",
    );
    let viewer_cards = read_json_opt(&citations_dir.join("citation_viewer_data.json"))
        .and_then(|v| v.get("cards").and_then(|c| c.as_object()).cloned())
        .unwrap_or_default();
    let mut llm_repair_map: HashMap<String, Value> = HashMap::new();
    if let Some(items) = read_json_opt(&citations_dir.join("references_repaired_llm.json"))
        .and_then(|v| v.get("items").and_then(|a| a.as_array()).cloned())
    {
        for it in items {
            if let Some(rid) = it.get("reference_id").and_then(|v| v.as_str()) {
                llm_repair_map.insert(rid.to_string(), it);
            }
        }
    }

    let mut targets = Vec::new();
    for r in refs.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
        let rid = r.get("reference_id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let status = viewer_cards
            .get(&rid)
            .and_then(|c| c.get("status"))
            .and_then(|v| v.as_str())
            .unwrap_or("unmatched")
            .to_string();
        if status == "verified" {
            continue;
        }
        let llm_item = llm_repair_map.get(&rid);
        let llm_parsed = llm_item.and_then(|it| it.get("parsed")).cloned().unwrap_or_else(|| json!({}));
        let possible_missing_doi = llm_item
            .and_then(|it| it.get("flags"))
            .and_then(|f| f.get("possible_missing_doi"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        targets.push(json!({
            "reference_id": rid,
            "raw_text": r.get("raw_text").and_then(|v| v.as_str()).unwrap_or(""),
            "status": status,
            "llm_parsed": llm_parsed,
            "parse_confidence": r.get("parse_confidence").and_then(|v| v.as_str()).unwrap_or("low"),
            "possible_missing_doi": possible_missing_doi,
        }));
    }

    if targets.is_empty() {
        println!("{}", json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "total_processed": 0,
            "with_suggestions": 0,
            "message": "No targets found — all references are already verified.",
        }));
        return;
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 40, "slot": slot, "model": model}));
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let system_prompt = r#"You are a bibliographic search specialist. Your task is to help find real publications in academic databases by generating effective search queries.
Do NOT invent DOIs, ISBNs, or other identifiers.
Suggest from: semantic_scholar, google_scholar, web_search, crossref, pubmed, google_books.
For recommended_action use: search_semantic_scholar, search_google_scholar, search_web, search_multiple, or defer.
Respond ONLY with a JSON object: {"references":[{"reference_id":"R018","parsed_reference":{},"suggested_sources":["semantic_scholar"],"search_queries":[{"source":"semantic_scholar","query":"..."}],"notes":["..."],"recommended_action":"search_semantic_scholar"}]}"#;

    let batch_size = 10;
    let total_batches = targets.len().div_ceil(batch_size);
    let mut all_suggestions: Vec<Value> = Vec::new();
    for bidx in 0..total_batches {
        let start = bidx * batch_size;
        let end = (start + batch_size).min(targets.len());
        let batch = &targets[start..end];
        let mut user_parts = vec![
            "# References for Search Query Generation\n".to_string(),
            "Below are unmatched references from the manuscript. For each one, suggest search queries and sources.\n".to_string(),
        ];
        for t in batch {
            let rid = t.get("reference_id").and_then(|v| v.as_str()).unwrap_or("");
            let status = t.get("status").and_then(|v| v.as_str()).unwrap_or("unknown");
            let raw = t.get("raw_text").and_then(|v| v.as_str()).unwrap_or("");
            user_parts.push(format!("## {} (status: {})", rid, status));
            user_parts.push(format!("Original text: `{}`", raw));
            if let Some(lp) = t.get("llm_parsed") {
                if lp.as_object().is_some_and(|m| !m.is_empty()) {
                    user_parts.push(format!("Parsed fields: {}", serde_json::to_string(lp).unwrap_or_default()));
                }
            }
            if t.get("possible_missing_doi").and_then(|v| v.as_bool()).unwrap_or(false) {
                user_parts.push("Note: possible_missing_doi = true (journal article without DOI)".to_string());
            }
            user_parts.push(String::new());
        }
        let msgs = vec![
            json!({"role": "system", "content": system_prompt}),
            json!({"role": "user", "content": user_parts.join("\n")}),
        ];
        let res = chat_completion(&prov, &msgs, 4_096, Some(0.2), 120, false);
        if !res.ok {
            let err = res.error.clone().unwrap_or_else(|| "Unknown".to_string());
            for t in batch {
                all_suggestions.push(json!({
                    "reference_id": t["reference_id"],
                    "parsed_reference": t["llm_parsed"],
                    "suggested_sources": [],
                    "search_queries": [],
                    "notes": [format!("LLM call failed: {}", err)],
                    "recommended_action": "defer",
                    "_error": err,
                }));
            }
            continue;
        }
        let Some(parsed) = parse_llm_json(res.content.as_deref().unwrap_or("")) else {
            for t in batch {
                all_suggestions.push(json!({
                    "reference_id": t["reference_id"],
                    "parsed_reference": t["llm_parsed"],
                    "suggested_sources": [],
                    "search_queries": [],
                    "notes": ["LLM response could not be parsed as JSON"],
                    "recommended_action": "defer",
                }));
            }
            continue;
        };
        let mut items = parsed
            .get("references")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if items.is_empty() && parsed.get("reference_id").is_some() {
            items.push(parsed.clone());
        }
        let batch_map: HashMap<&str, &Value> = batch
            .iter()
            .filter_map(|t| t.get("reference_id").and_then(|v| v.as_str()).map(|id| (id, t)))
            .collect();
        let mut returned = HashSet::new();
        for it in items {
            let rid = it.get("reference_id").and_then(|v| v.as_str()).unwrap_or("");
            let Some(t) = batch_map.get(rid) else { continue };
            returned.insert(rid.to_string());
            all_suggestions.push(json!({
                "reference_id": rid,
                "parsed_reference": it.get("parsed_reference").cloned().unwrap_or_else(|| t["llm_parsed"].clone()),
                "suggested_sources": it.get("suggested_sources").cloned().unwrap_or_else(|| json!([])),
                "search_queries": it.get("search_queries").cloned().unwrap_or_else(|| json!([])),
                "notes": it.get("notes").cloned().unwrap_or_else(|| json!([])),
                "recommended_action": it.get("recommended_action").cloned().unwrap_or_else(|| json!("defer")),
            }));
        }
        for t in batch {
            let rid = t.get("reference_id").and_then(|v| v.as_str()).unwrap_or("");
            if !returned.contains(rid) {
                all_suggestions.push(json!({
                    "reference_id": rid,
                    "parsed_reference": t["llm_parsed"],
                    "suggested_sources": [],
                    "search_queries": [],
                    "notes": ["LLM did not return this reference"],
                    "recommended_action": "defer",
                }));
            }
        }
        if bidx + 1 < total_batches {
            thread::sleep(Duration::from_millis(500));
        }
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "saving", "percent": 90, "slot": slot}));
    let now = jst_now_iso();
    write_json(
        &citations_dir.join("llm_search_suggestions.json"),
        &json!({
            "generated_at": now,
            "total_targets": targets.len(),
            "total_suggestions": all_suggestions.len(),
            "items": all_suggestions,
        }),
    );
    let mut md = vec![
        "# LLM Search Suggestions Report".to_string(),
        String::new(),
        format!("**Generated**: {}", now),
        String::new(),
        format!("**Total references**: {}", all_suggestions.len()),
        String::new(),
        "---".to_string(),
        String::new(),
    ];
    for s in &all_suggestions {
        md.push(format!("## {}", s.get("reference_id").and_then(|v| v.as_str()).unwrap_or("")));
        md.push(format!("**Recommended action**: {}", s.get("recommended_action").and_then(|v| v.as_str()).unwrap_or("defer")));
        md.push(String::new());
        if let Some(qs) = s.get("search_queries").and_then(|v| v.as_array()) {
            if !qs.is_empty() {
                md.push("### Search Queries".to_string());
                for q in qs {
                    md.push(format!(
                        "- **{}**: `{}`",
                        q.get("source").and_then(|v| v.as_str()).unwrap_or(""),
                        q.get("query").and_then(|v| v.as_str()).unwrap_or(""),
                    ));
                }
                md.push(String::new());
            }
        }
        md.push("---".to_string());
        md.push(String::new());
    }
    let _ = fs::write(citations_dir.join("llm_search_suggestions.md"), md.join("\n"));

    if let Some(obj) = proj.as_object_mut() {
        let ss = obj.entry("search_suggestions").or_insert_with(|| json!({}));
        if let Some(sso) = ss.as_object_mut() {
            sso.insert(slot.to_string(), json!({"status": "done", "generated_at": now}));
        }
    }
    write_json(&proj_path, &proj);

    let n_with = all_suggestions
        .iter()
        .filter(|s| {
            s.get("search_queries").and_then(|v| v.as_array()).is_some_and(|a| !a.is_empty())
                && s.get("_error").is_none()
        })
        .count();
    let n_defer = all_suggestions
        .iter()
        .filter(|s| s.get("recommended_action").and_then(|v| v.as_str()) == Some("defer"))
        .count();

    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "total_processed": targets.len(),
            "with_suggestions": n_with,
            "deferred": n_defer,
            "batches": total_batches,
            "message": format!("LLM search suggestions complete: {} references processed in {} batch(es). {} with search queries, {} deferred.", targets.len(), total_batches, n_with, n_defer),
        })
    );
}

// ═════════════════════════════════════════════════════════════════════════════
// 3. generate-llm-reference-flags
// ═════════════════════════════════════════════════════════════════════════════

const FLAG_FIELDS: &[&str] = &[
    "possible_missing_doi",
    "likely_government_or_web_document",
    "likely_book",
    "year_mismatch_possible_edition",
    "metadata_incomplete",
    "reference_style_needs_check",
    "bibliographic_accuracy_needs_check",
    "citation_context_needs_check",
    "needs_later_llm_check",
];

fn empty_flags() -> Value {
    let mut m = Map::new();
    for k in FLAG_FIELDS {
        m.insert((*k).to_string(), json!(false));
    }
    Value::Object(m)
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_generate_llm_reference_flags(
    project_dir: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
) {
    let task_id = "generate-llm-reference-flags";
    let proj_root = Path::new(project_dir);
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("NO_API_KEY", &format!("No API key provided. Use --api-key, --api-key-env, or set PRA_LLM_KEY_{} environment variable.", slot.to_uppercase()));
    };
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));
    let proj_path = proj_root.join("project.json");
    if !proj_path.is_file() {
        emit::fail("NO_PROJECT", "project.json not found.");
    }
    println!("{}", json!({"event": "progress", "task": task_id, "step": "analyze", "percent": 30, "slot": slot, "provider": provider, "model": model}));

    let citations_dir = proj_root.join("citations");
    let refs = read_json_required(
        &citations_dir.join("references_split.json"),
        "READ_ERROR",
        "references_split.json not found.",
    );
    let mut skip_ids = HashSet::new();
    for fname in ["db_verified_references.json", "human_verified_references.json"] {
        if let Some(items) = read_json_opt(&citations_dir.join(fname))
            .and_then(|v| v.get("items").and_then(|a| a.as_array()).cloned())
        {
            for it in items {
                if let Some(rid) = it.get("reference_id").and_then(|v| v.as_str()) {
                    skip_ids.insert(rid.to_string());
                }
            }
        }
    }
    let mut llm_map: HashMap<String, Value> = HashMap::new();
    if let Some(items) = read_json_opt(&citations_dir.join("references_repaired_llm.json"))
        .and_then(|v| v.get("items").and_then(|a| a.as_array()).cloned())
    {
        for it in items {
            if let Some(rid) = it.get("reference_id").and_then(|v| v.as_str()) {
                llm_map.insert(rid.to_string(), it);
            }
        }
    }

    let unmatched: Vec<Value> = refs
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| {
            r.get("reference_id")
                .and_then(|v| v.as_str())
                .is_some_and(|id| !skip_ids.contains(id))
        })
        .collect();

    let out_path = citations_dir.join("reference_llm_flags.json");
    let now = jst_now_iso();
    let result = if unmatched.is_empty() {
        json!({"total_analyzed": 0, "items": [], "generated_at": now})
    } else {
        let mut summaries = Vec::new();
        for r in &unmatched {
            let rid = r.get("reference_id").and_then(|v| v.as_str()).unwrap_or("");
            let parsed = r.get("parsed").unwrap_or(&Value::Null);
            let lp = llm_map.get(rid).and_then(|x| x.get("parsed")).unwrap_or(&Value::Null);
            let pick_s = |k: &str| {
                lp.get(k)
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .or_else(|| parsed.get(k).and_then(|v| v.as_str()))
                    .unwrap_or("")
            };
            let title = truncate_chars(pick_s("title"), 120);
            let mut s = format!("{}: \"{}\"", rid, title);
            if let Some(authors) = lp
                .get("authors")
                .and_then(|v| v.as_array())
                .or_else(|| parsed.get("authors").and_then(|v| v.as_array()))
            {
                let top: Vec<&str> = authors.iter().take(3).filter_map(|x| x.as_str()).collect();
                if !top.is_empty() {
                    s.push_str(&format!(" by {}", top.join(", ")));
                }
            }
            if let Some(y) = lp.get("year").or_else(|| parsed.get("year")).filter(|v| !v.is_null()) {
                s.push_str(&format!(" ({})", y));
            }
            let doi = pick_s("doi");
            if !doi.is_empty() {
                s.push_str(&format!(" DOI:{}", doi));
            }
            let bt = pick_s("book_title");
            if !bt.is_empty() {
                s.push_str(&format!(" [book: {}]", truncate_chars(bt, 80)));
            }
            let pub_s = pick_s("publisher");
            if !pub_s.is_empty() {
                s.push_str(&format!(" pub:{}", pub_s));
            }
            let url = pick_s("url");
            if !url.is_empty() {
                s.push_str(&format!(" url:{}", truncate_chars(url, 80)));
            }
            summaries.push(s);
        }

        let sys = r#"You are a bibliographic metadata analyst. For each reference in the list, evaluate whether it needs later checking by another LLM pass.
Output ONLY valid JSON: {"items":[{"reference_id":"R001","llm_flags":{"possible_missing_doi":false,"likely_government_or_web_document":false,"likely_book":false,"year_mismatch_possible_edition":false,"metadata_incomplete":false,"reference_style_needs_check":false,"bibliographic_accuracy_needs_check":false,"citation_context_needs_check":false,"needs_later_llm_check":false},"later_check_targets":[]}]}.
later_check_targets values: reference_style, bibliographic_accuracy, metadata_completion, citation_context_match."#;
        let usr = format!(
            "以下の未照合文献リストを分析し、各文献にフラグを設定してください。\n\n{}",
            summaries.join("\n")
        );
        let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
        let res = chat_completion(
            &prov,
            &[json!({"role": "system", "content": sys}), json!({"role": "user", "content": usr})],
            4_096,
            None,
            120,
            false,
        );
        let content = res.content.as_deref().unwrap_or("");
        if !res.ok || content.is_empty() {
            json!({"total_analyzed": 0, "items": [], "error": "LLM returned empty response", "generated_at": now})
        } else {
            let items: Vec<Value> = if let Some(data) = parse_llm_json(content) {
                data.get("items")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|it| {
                        let rid = it.get("reference_id").and_then(|v| v.as_str()).unwrap_or("");
                        let flags_in = it.get("llm_flags").unwrap_or(&Value::Null);
                        let mut nf = Map::new();
                        for k in FLAG_FIELDS {
                            nf.insert(
                                (*k).to_string(),
                                json!(flags_in.get(*k).and_then(|v| v.as_bool()).unwrap_or(false)),
                            );
                        }
                        json!({
                            "reference_id": rid,
                            "llm_flags": nf,
                            "later_check_targets": it.get("later_check_targets").cloned().unwrap_or_else(|| json!([])),
                        })
                    })
                    .collect()
            } else {
                unmatched
                    .iter()
                    .map(|r| {
                        json!({
                            "reference_id": r.get("reference_id").and_then(|v| v.as_str()).unwrap_or(""),
                            "llm_flags": empty_flags(),
                            "later_check_targets": [],
                        })
                    })
                    .collect()
            };
            json!({"total_analyzed": unmatched.len(), "items": items, "generated_at": now})
        }
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "save", "percent": 80}));
    write_json(&out_path, &result);
    let total_analyzed = result.get("total_analyzed").and_then(|v| v.as_u64()).unwrap_or(0);
    let later_count = result
        .get("items")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter(|it| {
                    it.get("llm_flags")
                        .and_then(|f| f.get("needs_later_llm_check"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                })
                .count()
        })
        .unwrap_or(0);
    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "total_analyzed": total_analyzed,
            "flagged_for_later": later_count,
            "saved_to": "reference_llm_flags.json",
            "message": format!("LLM flags generated: {} analyzed, {} flagged for later LLM check.", total_analyzed, later_count),
        })
    );
}

// ═════════════════════════════════════════════════════════════════════════════
// 4. repair-references-llm
// ═════════════════════════════════════════════════════════════════════════════

fn is_gov_url(url: &str) -> bool {
    let u = url.to_lowercase();
    const PATTERNS: &[&str] = &[
        ".go.jp", ".gov", "mhlw.go.jp", "e-stat.go.jp", "who.int", "cdc.gov", ".nhs.uk",
        "europa.eu", ".oecd.org", "unicef.org", "undp.org", "worldbank.org", ".un.org",
    ];
    PATTERNS.iter().any(|p| u.contains(p))
}

fn extract_trailing_publisher(title: &str) -> Option<(String, String, bool)> {
    let re = Regex::new(r"^(.*?)\s*\(([^()]{2,80})\)\s*\.?$").ok()?;
    let caps = re.captures(title.trim())?;
    let cleaned = caps.get(1)?.as_str().trim().to_string();
    let pub_raw = caps.get(2)?.as_str().trim().to_string();
    let pub_lower = pub_raw.to_lowercase();
    const KEYWORDS: &[&str] = &[
        "press", "routledge", "springer", "wiley", "elsevier", "sage", "guilford",
        "mcgraw-hill", "pearson", "macmillan", "basic books", "jossey-bass", "lippincott",
        "cengage", "norton", "harper", "penguin", "blackwell", "academic press", "oxford",
        "cambridge", "apa", "出版社", "書房", "書店",
    ];
    if !KEYWORDS.iter().any(|kw| pub_lower.contains(kw)) {
        return None;
    }
    let is_edited = cleaned.to_lowercase().contains("ed.") || cleaned.to_lowercase().contains("eds.");
    Some((cleaned, pub_raw, is_edited))
}

fn postprocess_repaired_item(item: &mut Value) {
    let Some(obj) = item.as_object_mut() else { return };
    let mut parsed = obj.get("parsed").cloned().unwrap_or_else(|| json!({}));
    let Some(pm) = parsed.as_object_mut() else { return };
    let mut flags = obj.get("flags").cloned().unwrap_or_else(|| json!({}));
    let Some(fm) = flags.as_object_mut() else { return };

    if let Some(bt) = pm.get("book_title").and_then(|v| v.as_str()).map(str::to_string) {
        if let Some((cleaned, pub_name, is_ed)) = extract_trailing_publisher(&bt) {
            pm.insert("book_title".to_string(), json!(cleaned));
            if pm.get("publisher").and_then(|v| v.as_str()).unwrap_or("").is_empty() {
                pm.insert("publisher".to_string(), json!(pub_name));
            }
            if is_ed && pm.get("editor").is_none() {
                pm.insert("editor".to_string(), json!([]));
            }
            fm.insert("likely_book".to_string(), json!(true));
            if pm.get("publication_type").and_then(|v| v.as_str()).unwrap_or("").is_empty() {
                pm.insert("publication_type".to_string(), json!(if is_ed { "edited_book" } else { "book" }));
            }
        }
    }

    if let Some(t) = pm.get("title").and_then(|v| v.as_str()).map(str::to_string) {
        let has_journal = !pm.get("journal").and_then(|v| v.as_str()).unwrap_or("").is_empty();
        if !has_journal {
            if let Some((cleaned, pub_name, is_ed)) = extract_trailing_publisher(&t) {
                pm.insert("title".to_string(), json!(cleaned));
                if pm.get("publisher").and_then(|v| v.as_str()).unwrap_or("").is_empty() {
                    pm.insert("publisher".to_string(), json!(pub_name));
                }
                if pm.get("book_title").and_then(|v| v.as_str()).unwrap_or("").is_empty() {
                    pm.insert("book_title".to_string(), json!(cleaned));
                }
                fm.insert("likely_book".to_string(), json!(true));
                if pm.get("publication_type").and_then(|v| v.as_str()).unwrap_or("").is_empty() {
                    pm.insert("publication_type".to_string(), json!(if is_ed { "edited_book" } else { "book" }));
                }
            }
        }
    }

    if let Some(url) = pm.get("url").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_string) {
        fm.insert("contains_url".to_string(), json!(true));
        if is_gov_url(&url) {
            fm.insert("likely_report_or_government_document".to_string(), json!(true));
            if pm.get("publication_type").and_then(|v| v.as_str()).unwrap_or("").is_empty() {
                pm.insert("publication_type".to_string(), json!("government_document"));
            }
        } else if pm.get("journal").and_then(|v| v.as_str()).unwrap_or("").is_empty()
            && pm.get("publication_type").and_then(|v| v.as_str()).unwrap_or("").is_empty()
        {
            pm.insert("publication_type".to_string(), json!("web_document"));
        }
    }

    if pm.get("editor").and_then(|v| v.as_array()).is_some_and(|a| !a.is_empty())
        || pm.get("isbn").and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty())
    {
        fm.insert("likely_book".to_string(), json!(true));
    }

    obj.insert("parsed".to_string(), parsed);
    obj.insert("flags".to_string(), flags);
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_repair_references_llm(
    project_dir: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
) {
    let task_id = "repair-references-llm";
    let proj_root = Path::new(project_dir);
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));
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
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("NO_API_KEY", &format!("No API key provided. Use --api-key, --api-key-env, or set PRA_LLM_KEY_{} environment variable.", slot.to_uppercase()));
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_inputs", "percent": 20, "slot": slot, "provider": provider, "model": model}));
    let viewer_cards = read_json_opt(&citations_dir.join("citation_viewer_data.json"))
        .and_then(|v| v.get("cards").and_then(|c| c.as_object()).cloned())
        .unwrap_or_default();
    let mut targets = Vec::new();
    for r in refs.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
        let rid = r.get("reference_id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let status = viewer_cards
            .get(&rid)
            .and_then(|c| c.get("status"))
            .and_then(|v| v.as_str())
            .unwrap_or("unmatched");
        let parse_conf = r.get("parse_confidence").and_then(|v| v.as_str()).unwrap_or("low");
        if matches!(status, "unmatched" | "suspicious" | "error") || parse_conf == "low" {
            targets.push(json!({
                "reference_id": rid,
                "raw_text": r.get("raw_text").and_then(|v| v.as_str()).unwrap_or(""),
                "parsed": r.get("parsed").cloned().unwrap_or_else(|| json!({})),
                "status": status,
                "parse_confidence": parse_conf,
            }));
        }
    }
    if targets.is_empty() {
        println!("{}", json!({"event": "done", "task": task_id, "slot": slot, "total_processed": 0, "repaired": 0, "message": "No targets found."}));
        return;
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 40, "slot": slot, "model": model}));
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let sys = r#"You are a bibliographic data extraction specialist. Re-parse raw reference text into structured bibliographic fields. Do NOT invent or guess missing fields (use null).
Publication types: journal_article, book, edited_book, book_chapter, report, government_document, web_document, conference_paper, manual, other.
Respond ONLY with JSON: {"references":[{"reference_id":"R001","parsed":{"authors":[],"year":2020,"title":null,"journal":null,"book_title":null,"editor":[],"publisher":null,"volume":null,"issue":null,"pages":null,"doi":null,"url":null,"isbn":null,"publication_type":"journal_article"},"flags":{"possible_missing_doi":false,"contains_url":false,"likely_book":false,"likely_report_or_government_document":false,"needs_human_review":false},"warnings":[],"confidence":"high"}]}"#;

    let batch_size = 10;
    let total_batches = targets.len().div_ceil(batch_size);
    let mut all_repaired: Vec<Value> = Vec::new();
    for bidx in 0..total_batches {
        let start = bidx * batch_size;
        let end = (start + batch_size).min(targets.len());
        let batch = &targets[start..end];
        let mut user_parts = vec![
            "# References to Re-parse\n".to_string(),
            "Parse each reference into structured bibliographic data.\n".to_string(),
        ];
        for t in batch {
            user_parts.push(format!(
                "## {} (current status: {}, parse: {})\n```\n{}\n```\n",
                t["reference_id"].as_str().unwrap_or(""),
                t["status"].as_str().unwrap_or("unknown"),
                t["parse_confidence"].as_str().unwrap_or("low"),
                t["raw_text"].as_str().unwrap_or(""),
            ));
        }
        let res = chat_completion(
            &prov,
            &[json!({"role": "system", "content": sys}), json!({"role": "user", "content": user_parts.join("\n")})],
            4_096,
            Some(0.0),
            120,
            false,
        );
        if !res.ok {
            let err = res.error.clone().unwrap_or_else(|| "Unknown".to_string());
            for t in batch {
                all_repaired.push(json!({
                    "reference_id": t["reference_id"],
                    "raw_reference_text": t["raw_text"],
                    "parsed": t["parsed"],
                    "flags": {"needs_human_review": true},
                    "warnings": [format!("LLM call failed: {}", err)],
                    "confidence": "low",
                    "_error": err,
                }));
            }
            continue;
        }
        let Some(parsed) = parse_llm_json(res.content.as_deref().unwrap_or("")) else {
            for t in batch {
                all_repaired.push(json!({
                    "reference_id": t["reference_id"],
                    "raw_reference_text": t["raw_text"],
                    "parsed": t["parsed"],
                    "flags": {"needs_human_review": true},
                    "warnings": ["LLM response could not be parsed as JSON"],
                    "confidence": "low",
                }));
            }
            continue;
        };
        let mut items = parsed.get("references").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        if items.is_empty() && parsed.get("reference_id").is_some() {
            items.push(parsed.clone());
        }
        let batch_map: HashMap<&str, &Value> = batch
            .iter()
            .filter_map(|t| t.get("reference_id").and_then(|v| v.as_str()).map(|id| (id, t)))
            .collect();
        let mut returned = HashSet::new();
        for it in items {
            let rid = it.get("reference_id").and_then(|v| v.as_str()).unwrap_or("");
            let Some(t) = batch_map.get(rid) else { continue };
            returned.insert(rid.to_string());
            all_repaired.push(json!({
                "reference_id": rid,
                "raw_reference_text": t["raw_text"],
                "parsed": it.get("parsed").cloned().unwrap_or_else(|| t["parsed"].clone()),
                "flags": it.get("flags").cloned().unwrap_or_else(|| json!({})),
                "warnings": it.get("warnings").cloned().unwrap_or_else(|| json!([])),
                "confidence": it.get("confidence").cloned().unwrap_or_else(|| json!("medium")),
            }));
        }
        for t in batch {
            let rid = t.get("reference_id").and_then(|v| v.as_str()).unwrap_or("");
            if !returned.contains(rid) {
                all_repaired.push(json!({
                    "reference_id": rid,
                    "raw_reference_text": t["raw_text"],
                    "parsed": t["parsed"],
                    "flags": {"needs_human_review": true},
                    "warnings": ["LLM did not return this reference"],
                    "confidence": "low",
                }));
            }
        }
        if bidx + 1 < total_batches {
            thread::sleep(Duration::from_millis(500));
        }
    }

    for item in &mut all_repaired {
        postprocess_repaired_item(item);
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "saving", "percent": 90, "slot": slot}));
    let now = jst_now_iso();
    write_json(
        &citations_dir.join("references_repaired_llm.json"),
        &json!({
            "generated_at": now,
            "total_targets": targets.len(),
            "total_repaired": all_repaired.len(),
            "items": all_repaired,
        }),
    );

    let mut md = vec![
        "# LLM Reference Re-Parsing Report".to_string(),
        String::new(),
        format!("**Generated**: {}", now),
        format!("**Total repaired**: {}", all_repaired.len()),
        String::new(),
        "---".to_string(),
        String::new(),
    ];
    let mut by_type: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    for r in &all_repaired {
        let pt = r
            .get("parsed")
            .and_then(|p| p.get("publication_type"))
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        by_type.entry(pt).or_default().push(r);
    }
    for (pt, items) in by_type {
        md.push(format!("## {} ({})", pt, items.len()));
        md.push(String::new());
        for r in items {
            let rid = r.get("reference_id").and_then(|v| v.as_str()).unwrap_or("");
            let conf = r.get("confidence").and_then(|v| v.as_str()).unwrap_or("?");
            let raw = truncate_chars(r.get("raw_reference_text").and_then(|v| v.as_str()).unwrap_or(""), 200);
            md.push(format!("### {} — confidence: {}\n\n**Raw**: {}\n", rid, conf, raw));
        }
    }
    let _ = fs::write(citations_dir.join("references_repaired_llm.md"), md.join("\n"));

    let n_repaired = all_repaired
        .iter()
        .filter(|r| r.get("confidence").and_then(|v| v.as_str()) != Some("low") && r.get("_error").is_none())
        .count();
    let n_with_url = all_repaired
        .iter()
        .filter(|r| r.get("parsed").and_then(|p| p.get("url")).and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty()))
        .count();
    let n_likely_book = all_repaired
        .iter()
        .filter(|r| r.get("flags").and_then(|f| f.get("likely_book")).and_then(|v| v.as_bool()).unwrap_or(false))
        .count();
    let n_missing_doi = all_repaired
        .iter()
        .filter(|r| r.get("flags").and_then(|f| f.get("possible_missing_doi")).and_then(|v| v.as_bool()).unwrap_or(false))
        .count();

    append_log(
        &proj_root.join("logs").join("citation_db.log"),
        &format!(
            "[{}] repair-references-llm ({}): processed={}, repaired={}, with_url={}, likely_book={}, missing_doi={}\n",
            now, slot, targets.len(), n_repaired, n_with_url, n_likely_book, n_missing_doi
        ),
    );
    touch_project_updated_at(&proj_path);

    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "total_processed": targets.len(),
            "repaired": n_repaired,
            "with_url": n_with_url,
            "likely_book": n_likely_book,
            "possible_missing_doi": n_missing_doi,
            "batches": total_batches,
            "message": format!("LLM repair complete: {} references processed in {} batch(es). {} repaired, {} with URL, {} likely book, {} possible missing DOI.", targets.len(), total_batches, n_repaired, n_with_url, n_likely_book, n_missing_doi),
        })
    );
}

// ═════════════════════════════════════════════════════════════════════════════
// 5. resolve-journals-llm
// ═════════════════════════════════════════════════════════════════════════════

fn build_db_map(data: Option<Value>) -> HashMap<String, Value> {
    let mut m = HashMap::new();
    if let Some(items) = data.and_then(|d| d.get("items").and_then(|v| v.as_array()).cloned()) {
        for it in items {
            if let Some(rid) = it.get("reference_id").and_then(|v| v.as_str()) {
                m.insert(rid.to_string(), it);
            }
        }
    }
    m
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_resolve_journals_llm(
    project_dir: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
) {
    let task_id = "resolve-journals-llm";
    let proj_root = Path::new(project_dir);
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));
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
    let cr_path = citations_dir.join("db_crossref_results.json");
    let pm_path = citations_dir.join("db_pubmed_results.json");
    if !cr_path.is_file() && !pm_path.is_file() {
        emit::fail("NO_DB_RESULTS", "Neither db_crossref_results.json nor db_pubmed_results.json found. Run citation-db-crossref or citation-db-pubmed first.");
    }
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("NO_API_KEY", &format!("No API key provided. Use --api-key, --api-key-env, or set PRA_LLM_KEY_{} environment variable.", slot.to_uppercase()));
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_inputs", "percent": 20, "slot": slot, "provider": provider, "model": model}));
    let cr_map = build_db_map(read_json_opt(&cr_path));
    let pm_map = build_db_map(read_json_opt(&pm_path));

    let mut pairs_map: BTreeMap<(String, String), (String, String)> = BTreeMap::new();
    let mut ref_parsed: Vec<(String, String)> = Vec::new();
    for r in refs.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
        let Some(rid) = r.get("reference_id").and_then(|v| v.as_str()).map(str::to_string) else { continue };
        let orig = r
            .get("parsed")
            .and_then(|p| p.get("journal"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if orig.is_empty() {
            continue;
        }
        for db_map in [&cr_map, &pm_map] {
            if let Some(item) = db_map.get(&rid) {
                if item.get("status").and_then(|v| v.as_str()) == Some("matched") {
                    let comp = item.get("comparison").unwrap_or(&Value::Null);
                    if matches!(comp.get("title_match").and_then(|v| v.as_str()), Some("exact" | "fuzzy"))
                        && comp.get("journal_match").and_then(|v| v.as_str()) == Some("mismatch")
                    {
                        let db_j = item
                            .get("result")
                            .and_then(|x| x.get("journal"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        if !db_j.is_empty() {
                            pairs_map
                                .entry((orig.to_lowercase(), db_j.to_lowercase()))
                                .or_insert_with(|| (orig.clone(), db_j));
                        }
                    }
                }
            }
        }
        ref_parsed.push((rid, orig));
    }

    if pairs_map.is_empty() {
        println!("{}", json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "total_pairs": 0,
            "resolved_identity": 0,
            "resolved_style": 0,
            "still_mismatch": 0,
            "total_references_updated": 0,
            "batches": 0,
            "message": "No journal mismatches found with matching titles.",
        }));
        return;
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 40, "slot": slot, "model": model}));
    let unique_pairs: Vec<(String, String)> = pairs_map.into_values().collect();
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let sys = r#"You are an expert in academic journal names and their abbreviations. Determine whether two journal names refer to the same journal.
Categories: "identity" (same journal, uncommon abbreviation/misspelling), "style" (same journal, different standard abbreviation style: nlm/iso/full/vancouver), "mismatch" (different journals). If unsure, say "mismatch".
Respond ONLY with JSON: {"results":[{"i":0,"identity":"identity","style":null,"reasoning":"Brief explanation"}]}"#;

    let batch_size = 20;
    let total_batches = unique_pairs.len().div_ceil(batch_size);
    let mut all_results: Vec<Value> = Vec::new();
    for bidx in 0..total_batches {
        let start = bidx * batch_size;
        let end = (start + batch_size).min(unique_pairs.len());
        let batch = &unique_pairs[start..end];
        let mut user_parts = vec!["Determine whether each journal name pair refers to the same journal:\n".to_string()];
        for (i, (orig, db)) in batch.iter().enumerate() {
            user_parts.push(serde_json::to_string(&json!({"i": i, "original": orig, "db": db})).unwrap_or_default());
        }
        let res = chat_completion(
            &prov,
            &[json!({"role": "system", "content": sys}), json!({"role": "user", "content": user_parts.join("\n")})],
            2_048,
            Some(0.0),
            60,
            false,
        );
        if !res.ok {
            let err = res.error.clone().unwrap_or_else(|| "Unknown".to_string());
            for (orig, db) in batch {
                all_results.push(json!({"original": orig, "db": db, "identity": "mismatch", "style": null, "reasoning": format!("LLM call failed: {}", err), "_error": err}));
            }
            continue;
        }
        let Some(parsed) = parse_llm_json(res.content.as_deref().unwrap_or("")) else {
            for (orig, db) in batch {
                all_results.push(json!({"original": orig, "db": db, "identity": "mismatch", "style": null, "reasoning": "LLM response could not be parsed as JSON"}));
            }
            continue;
        };
        let mut by_idx: HashMap<usize, Value> = HashMap::new();
        for r in parsed.get("results").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
            if let Some(idx) = r.get("i").and_then(|v| v.as_u64()) {
                by_idx.insert(idx as usize, r);
            }
        }
        for (i, (orig, db)) in batch.iter().enumerate() {
            let r = by_idx.get(&i);
            let identity = r
                .and_then(|x| x.get("identity"))
                .and_then(|v| v.as_str())
                .filter(|s| matches!(*s, "identity" | "style" | "mismatch"))
                .unwrap_or("mismatch");
            let style = r
                .and_then(|x| x.get("style"))
                .and_then(|v| v.as_str())
                .filter(|s| matches!(*s, "nlm" | "iso" | "full" | "vancouver"));
            let reasoning = r.and_then(|x| x.get("reasoning")).and_then(|v| v.as_str()).unwrap_or("");
            all_results.push(json!({"original": orig, "db": db, "identity": identity, "style": style, "reasoning": reasoning}));
        }
        if bidx + 1 < total_batches {
            thread::sleep(Duration::from_millis(500));
        }
    }

    let mut pair_lookup: HashMap<(String, String), &Value> = HashMap::new();
    for r in &all_results {
        let o = r.get("original").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
        let d = r.get("db").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
        pair_lookup.insert((o, d), r);
    }

    let score = |m: Option<&&Value>| -> u8 {
        match m.and_then(|v| v.get("identity")).and_then(|x| x.as_str()) {
            Some("identity") => 3,
            Some("style") => 2,
            Some(_) => 1,
            None => 0,
        }
    };
    let mut ref_results = Vec::new();
    for (rid, orig) in &ref_parsed {
        let find_match = |db_map: &HashMap<String, Value>| -> Option<&&Value> {
            let item = db_map.get(rid)?;
            if item.get("status").and_then(|v| v.as_str()) != Some("matched") {
                return None;
            }
            let comp = item.get("comparison").unwrap_or(&Value::Null);
            if !matches!(comp.get("title_match").and_then(|v| v.as_str()), Some("exact" | "fuzzy"))
                || comp.get("journal_match").and_then(|v| v.as_str()) != Some("mismatch")
            {
                return None;
            }
            let db_j = item.get("result").and_then(|x| x.get("journal")).and_then(|v| v.as_str())?.trim();
            pair_lookup.get(&(orig.to_lowercase(), db_j.to_lowercase()))
        };
        let cr_m = find_match(&cr_map);
        let pm_m = find_match(&pm_map);
        if cr_m.is_some() || pm_m.is_some() {
            let (best, src) = if score(cr_m) >= score(pm_m) {
                (cr_m.unwrap(), "crossref")
            } else {
                (pm_m.unwrap(), "pubmed")
            };
            ref_results.push(json!({
                "reference_id": rid,
                "original_journal": orig,
                "db_journal": best["db"],
                "identity": best["identity"],
                "style": best["style"],
                "reasoning": best["reasoning"],
                "source": src,
            }));
        }
    }

    let resolved_identity = all_results.iter().filter(|r| r.get("identity").and_then(|v| v.as_str()) == Some("identity")).count();
    let resolved_style = all_results.iter().filter(|r| r.get("identity").and_then(|v| v.as_str()) == Some("style")).count();
    let still_mismatch = all_results.iter().filter(|r| r.get("identity").and_then(|v| v.as_str()) == Some("mismatch")).count();
    let now = jst_now_iso();

    println!("{}", json!({"event": "progress", "task": task_id, "step": "saving", "percent": 90, "slot": slot}));
    write_json(
        &citations_dir.join("journal_resolve_llm.json"),
        &json!({
            "generated_at": now,
            "total_unique_pairs": unique_pairs.len(),
            "pairs": all_results,
            "references": ref_results,
            "summary": {
                "resolved_identity": resolved_identity,
                "resolved_style": resolved_style,
                "still_mismatch": still_mismatch,
                "total_references_updated": ref_results.len(),
            },
        }),
    );
    append_log(
        &proj_root.join("logs").join("citation_db.log"),
        &format!(
            "[{}] resolve-journals-llm ({}): pairs={}, identity={}, style={}, mismatch={}, refs_updated={}\n",
            now, slot, unique_pairs.len(), resolved_identity, resolved_style, still_mismatch, ref_results.len()
        ),
    );
    touch_project_updated_at(&proj_path);

    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "total_pairs": unique_pairs.len(),
            "resolved_identity": resolved_identity,
            "resolved_style": resolved_style,
            "still_mismatch": still_mismatch,
            "total_references_updated": ref_results.len(),
            "batches": total_batches,
            "message": format!("Journal disambiguation complete: {} unique pairs in {} batch(es). {} identity, {} style, {} still mismatch. {} references updated.", unique_pairs.len(), total_batches, resolved_identity, resolved_style, still_mismatch, ref_results.len()),
        })
    );
}

// ═════════════════════════════════════════════════════════════════════════════
// 6 & 7. search-references-llm & search-single-reference-llm
// ═════════════════════════════════════════════════════════════════════════════

const SEARCH_REFS_SYSTEM_PROMPT: &str = r#"You are an expert academic librarian and citation specialist. Identify references that could not be matched by Crossref or PubMed using your training knowledge.
Do NOT invent DOIs or ISBNs. For government_document, report, or web_document, include URL in corrected.url and source_urls when known.
Respond ONLY with JSON: {"references":[{"reference_id":"R001","confidence":"high|medium|low|none","publication_type":"journal_article|book|edited_book|book_chapter|report|government_document|web_document|conference_paper|other","corrected":{"authors":[],"year":2020,"title":"...","journal":"..."},"notes":"...","source_urls":[]}]}"#;

fn build_search_refs_user_msg(batch: &[Value]) -> String {
    let mut parts = vec![
        "The following references could not be matched by Crossref or PubMed.".to_string(),
        "Please identify each one using your knowledge of academic literature.".to_string(),
        String::new(),
    ];
    for t in batch {
        let rid = t.get("reference_id").and_then(|v| v.as_str()).unwrap_or("");
        let raw = t.get("raw_text").and_then(|v| v.as_str()).unwrap_or("");
        let p = t.get("parsed").unwrap_or(&Value::Null);
        parts.push(format!("## {}\n```\n{}\n```", rid, raw));
        if let Some(title) = p.get("title").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            parts.push(format!("Parsed title: {}", title));
        }
        if let Some(j) = p.get("journal").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            parts.push(format!("Parsed journal: {}", j));
        }
        if let Some(y) = p.get("year").filter(|v| !v.is_null()) {
            parts.push(format!("Parsed year: {}", y));
        }
        parts.push(String::new());
    }
    parts.join("\n")
}

fn normalize_search_item(rid: &str, raw_text: &str, r: Option<&Value>) -> Value {
    let confidence = r
        .and_then(|x| x.get("confidence"))
        .and_then(|v| v.as_str())
        .unwrap_or("medium");
    let identified = matches!(confidence, "high" | "medium");
    let ptype = r
        .and_then(|x| x.get("publication_type"))
        .and_then(|v| v.as_str())
        .unwrap_or("?");
    let corrected = r
        .and_then(|x| x.get("corrected"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let has_doi = corrected
        .get("doi")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.is_empty());
    let missing_doi = identified
        && confidence == "high"
        && !has_doi
        && !matches!(ptype, "government_document" | "web_document");
    json!({
        "reference_id": rid,
        "raw_text": raw_text,
        "identified": identified,
        "confidence": confidence,
        "publication_type": ptype,
        "corrected": corrected,
        "missing_doi_confirmed": missing_doi,
        "notes": r.and_then(|x| x.get("notes")).cloned().unwrap_or_else(|| json!("")),
        "source_urls": r.and_then(|x| x.get("source_urls")).cloned().unwrap_or_else(|| json!([])),
        "error": r.and_then(|x| x.get("error")).cloned().unwrap_or(Value::Null),
    })
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_search_references_llm(
    project_dir: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
) {
    let task_id = "search-references-llm";
    let proj_root = Path::new(project_dir);
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));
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
    let unmatched = read_json_required(
        &citations_dir.join("db_unmatched_references.json"),
        "NO_UNMATCHED",
        "citations/db_unmatched_references.json not found. Run citation-db-unmatched-report first.",
    );
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("NO_API_KEY", &format!("No API key provided. Use --api-key, --api-key-env, or set PRA_LLM_KEY_{} environment variable.", slot.to_uppercase()));
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_inputs", "percent": 20, "slot": slot, "provider": provider, "model": model}));
    let mut unmatched_ids: Vec<String> = unmatched
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|it| it.get("reference_id").and_then(|v| v.as_str()).map(str::to_string))
        .filter(|s| !s.is_empty())
        .collect();
    unmatched_ids.sort();
    unmatched_ids.dedup();

    let mut ref_map: HashMap<String, Value> = HashMap::new();
    for r in refs.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
        if let Some(rid) = r.get("reference_id").and_then(|v| v.as_str()) {
            ref_map.insert(rid.to_string(), r);
        }
    }
    let targets: Vec<Value> = unmatched_ids
        .into_iter()
        .filter_map(|rid| {
            let r = ref_map.get(&rid)?;
            Some(json!({
                "reference_id": rid,
                "raw_text": r.get("raw_text").and_then(|v| v.as_str()).unwrap_or(""),
                "parsed": r.get("parsed").cloned().unwrap_or_else(|| json!({})),
            }))
        })
        .collect();
    if targets.is_empty() {
        println!("{}", json!({"event": "done", "task": task_id, "slot": slot, "total_processed": 0, "identified": 0, "uncertain": 0, "batches": 0, "message": "No unmatched references found."}));
        return;
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 40, "slot": slot, "model": model}));
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let log_path = proj_root.join("logs").join("llm_search.log");
    let batch_size = 5;
    let total_batches = targets.len().div_ceil(batch_size);
    let mut all_results: Vec<Value> = Vec::new();
    for bidx in 0..total_batches {
        let start = bidx * batch_size;
        let end = (start + batch_size).min(targets.len());
        let batch = &targets[start..end];
        let res = chat_completion(
            &prov,
            &[json!({"role": "system", "content": SEARCH_REFS_SYSTEM_PROMPT}), json!({"role": "user", "content": build_search_refs_user_msg(batch)})],
            8_192,
            Some(0.0),
            300,
            false,
        );
        if !res.ok {
            let err = res.error.clone().unwrap_or_else(|| "LLM call failed".to_string());
            for t in batch {
                all_results.push(json!({
                    "reference_id": t["reference_id"],
                    "raw_text": t["raw_text"],
                    "identified": false,
                    "confidence": "none",
                    "error": err,
                }));
            }
            continue;
        }
        let Some(parsed) = parse_llm_json(res.content.as_deref().unwrap_or("")) else {
            append_log(&log_path, &format!("[{}] ERROR: Could not parse batch {}\n", jst_now_iso(), bidx + 1));
            for t in batch {
                all_results.push(json!({
                    "reference_id": t["reference_id"],
                    "raw_text": t["raw_text"],
                    "identified": false,
                    "confidence": "none",
                    "error": "LLM response could not be parsed as JSON",
                }));
            }
            continue;
        };
        let mut by_id: HashMap<String, Value> = HashMap::new();
        for r in parsed.get("references").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
            if let Some(rid) = r.get("reference_id").and_then(|v| v.as_str()) {
                by_id.insert(rid.to_string(), r);
            }
        }
        let mut batch_ident = 0usize;
        for t in batch {
            let rid = t.get("reference_id").and_then(|v| v.as_str()).unwrap_or("");
            let raw = t.get("raw_text").and_then(|v| v.as_str()).unwrap_or("");
            let item = normalize_search_item(rid, raw, by_id.get(rid));
            if item.get("identified").and_then(|v| v.as_bool()).unwrap_or(false) {
                batch_ident += 1;
            }
            all_results.push(item);
        }
        let pct = ((bidx + 1) * 90) / total_batches;
        println!("{}", json!({
            "event": "progress",
            "task": task_id,
            "step": "batch_complete",
            "percent": pct,
            "slot": slot,
            "batch": bidx + 1,
            "total_batches": total_batches,
            "batch_size": batch.len(),
            "batch_identified": batch_ident,
            "cumulative_identified": all_results.iter().filter(|r| r.get("identified").and_then(|v| v.as_bool()).unwrap_or(false)).count(),
        }));
        if bidx + 1 < total_batches {
            thread::sleep(Duration::from_millis(500));
        }
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "saving", "percent": 90, "slot": slot}));
    let now = jst_now_iso();
    write_json(
        &citations_dir.join("references_searched_llm.json"),
        &json!({"generated_at": now, "total_targets": targets.len(), "items": all_results}),
    );
    let mut md = vec![
        "# LLM Reference Search Report".to_string(),
        String::new(),
        format!("**Generated**: {}", now),
        format!("**Total searched**: {}", all_results.len()),
        String::new(),
        "---".to_string(),
        String::new(),
    ];
    for (conf, label) in [("high", "高確度で特定"), ("medium", "中確度"), ("low", "低確度（参考情報）"), ("none", "特定できず")] {
        let items: Vec<&Value> = all_results.iter().filter(|r| r.get("confidence").and_then(|v| v.as_str()) == Some(conf)).collect();
        if items.is_empty() {
            continue;
        }
        md.push(format!("## {} ({}件)\n", label, items.len()));
        for r in items {
            md.push(format!("### {}\n\n**元のテキスト**: {}\n", r.get("reference_id").and_then(|v| v.as_str()).unwrap_or(""), truncate_chars(r.get("raw_text").and_then(|v| v.as_str()).unwrap_or(""), 200)));
        }
    }
    let _ = fs::write(citations_dir.join("references_searched_llm.md"), md.join("\n"));

    let n_ident = all_results.iter().filter(|r| r.get("identified").and_then(|v| v.as_bool()).unwrap_or(false)).count();
    let n_unc = all_results.iter().filter(|r| !r.get("identified").and_then(|v| v.as_bool()).unwrap_or(false) && r.get("confidence").and_then(|v| v.as_str()) != Some("none")).count();
    append_log(
        &proj_root.join("logs").join("citation_db.log"),
        &format!("[{}] search-references-llm ({}): processed={}, identified={}, uncertain={}, batches={}\n", now, slot, targets.len(), n_ident, n_unc, total_batches),
    );
    touch_project_updated_at(&proj_path);

    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "total_processed": targets.len(),
            "identified": n_ident,
            "uncertain": n_unc,
            "batches": total_batches,
            "message": format!("LLM reference search complete: {} references in {} batch(es). {} identified, {} uncertain.", targets.len(), total_batches, n_ident, n_unc),
        })
    );
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_search_single_reference_llm(
    project_dir: &str,
    reference_id: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
) {
    let task_id = "search-single-reference-llm";
    let proj_root = Path::new(project_dir);
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "reference_id": reference_id, "slot": slot}));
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
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("NO_API_KEY", &format!("No API key provided. Use --api-key, --api-key-env, or set PRA_LLM_KEY_{} environment variable.", slot.to_uppercase()));
    };
    let Some(ref_obj) = refs
        .get("items")
        .and_then(|v| v.as_array())
        .and_then(|a| a.iter().find(|r| r.get("reference_id").and_then(|v| v.as_str()) == Some(reference_id)))
        .cloned()
    else {
        emit::fail("SEARCH_SINGLE_FAILED", &format!("Reference {} not found in references_split.json", reference_id));
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 30, "reference_id": reference_id, "slot": slot, "model": model}));
    let target = json!({
        "reference_id": reference_id,
        "raw_text": ref_obj.get("raw_text").and_then(|v| v.as_str()).unwrap_or(""),
        "parsed": ref_obj.get("parsed").cloned().unwrap_or_else(|| json!({})),
    });
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let res = chat_completion(
        &prov,
        &[json!({"role": "system", "content": SEARCH_REFS_SYSTEM_PROMPT}), json!({"role": "user", "content": build_search_refs_user_msg(&[target.clone()])})],
        4_096,
        Some(0.0),
        120,
        false,
    );
    let raw = target["raw_text"].as_str().unwrap_or("");
    let item = if !res.ok {
        json!({"reference_id": reference_id, "raw_text": raw, "identified": false, "confidence": "none", "error": res.error.unwrap_or_else(|| "LLM call failed".to_string())})
    } else if let Some(parsed) = parse_llm_json(res.content.as_deref().unwrap_or("")) {
        let first = parsed.get("references").and_then(|v| v.as_array()).and_then(|a| a.first());
        normalize_search_item(reference_id, raw, first)
    } else {
        json!({"reference_id": reference_id, "raw_text": raw, "identified": false, "confidence": "none", "error": "LLM response could not be parsed as JSON"})
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "saving", "percent": 80, "reference_id": reference_id, "slot": slot}));
    let now = jst_now_iso();
    let single_path = citations_dir
        .join("llm_search_single")
        .join(format!("{}_{}.json", reference_id, slot));
    write_json(&single_path, &json!({"generated_at": now, "reference_id": reference_id, "slot": slot, "item": item}));

    let searched_path = citations_dir.join("references_searched_llm.json");
    let mut existing = read_json_opt(&searched_path)
        .unwrap_or_else(|| json!({"generated_at": now, "total_targets": 0, "items": []}));
    if let Some(obj) = existing.as_object_mut() {
        let mut items = obj.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        items.retain(|it| it.get("reference_id").and_then(|v| v.as_str()) != Some(reference_id));
        items.push(item.clone());
        obj.insert("total_targets".to_string(), json!(items.len()));
        obj.insert("items".to_string(), Value::Array(items));
        obj.insert("generated_at".to_string(), json!(now));
    }
    write_json(&searched_path, &existing);

    let identified = item.get("identified").and_then(|v| v.as_bool()).unwrap_or(false);
    let confidence = item.get("confidence").and_then(|v| v.as_str()).unwrap_or("none");
    append_log(
        &proj_root.join("logs").join("citation_db.log"),
        &format!("[{}] search-single-reference-llm ({}): reference_id={}, identified={}, confidence={}\n", now, slot, reference_id, identified, confidence),
    );

    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "reference_id": reference_id,
            "slot": slot,
            "identified": identified,
            "confidence": confidence,
            "message": format!("LLM search for {} complete (identified={}, confidence={})", reference_id, identified, confidence),
        })
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_journal_profile_defaults_and_publisher_extraction() {
        let merged = apply_journal_profile_defaults(json!({"journal_name": "Scientific Reports", "metrics": {"impact_factor": "3.8"}}));
        assert_eq!(merged["journal_name"], "Scientific Reports");
        assert_eq!(merged["metrics"]["impact_factor"], "3.8");
        assert_eq!(merged["publication_criteria"]["novelty_required"], "unknown");

        let (cleaned, pub_name, is_ed) = extract_trailing_publisher("The Parental Brain (Oxford University Press)").unwrap();
        assert_eq!(cleaned, "The Parental Brain");
        assert_eq!(pub_name, "Oxford University Press");
        assert!(!is_ed);
        assert!(is_gov_url("https://www.mhlw.go.jp/report.pdf"));
        assert!(!is_gov_url("https://example.org/paper"));
    }
}
