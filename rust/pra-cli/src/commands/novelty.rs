//! Novelty check commands (`novelty/*`).
//!
//! Currently implemented:
//! - `novelty-deep-research-prompt` (template fill, no LLM)
//! - `novelty-journal-search-prompt` (template fill, no LLM)

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use chrono::{FixedOffset, Utc};
use serde_json::{json, Value};

use crate::emit;
use crate::json_repair::parse_llm_json;
use crate::llm_client::{chat_completion, log_llm_call, resolve_llm_api_key, LlmProvider};
use crate::llm_prompts::truncate_chars;

const NOVELTY_DEEP_RESEARCH_PROMPT_BROAD: &str = r#"You are a research assistant specializing in literature surveys in medicine, psychology, and social sciences.
Based on the manuscript summary below, evaluate its novelty, originality, limitations, and fit with the target journal by comparing it against prior studies.

The goal is NOT simply to check "whether similar papers exist."
The goal is to make a multi-faceted judgment about what is truly new (or not new) about this manuscript relative to the existing literature.

【Manuscript Summary】
Use the following information for your investigation.

- Research Topic:
{research_topic}

- Objective:
{objective}

- Participants / Sample:
{sample_summary}

- Study Design:
{design}

- Intervention / Survey / Observation Details:
{methods_summary}

- Measures / Outcomes Used:
{measures}

- Statistical Analyses:
{statistics}

- Main Findings:
{findings}

- Contributions Claimed by Authors:
{claimed_contributions}

- Target Journal:
{target_journal}

---

Investigate the following perspectives, citing specific references wherever possible.

1. Key prior studies on the same research topic
   - List representative papers.
   - For each, summarize the objective, participants, sample size, country/region, study design, primary outcomes, and main findings.

2. Studies with similar participants / samples
   - Search for studies with similar age groups, diseases/symptoms, clinical populations, settings, regions, or cultural backgrounds.
   - Indicate where the participants overlap with and differ from the current manuscript.

3. Studies using similar methods / interventions / survey designs
   - Search for studies employing similar interventions, observations, surveys, practices, or evaluation methods.
   - Judge whether the manuscript's methods are standard, innovative, or unusual compared to prior work.

4. Studies using similar outcomes / measures
   - Search for studies using measures or outcomes similar to those in the current manuscript.
   - Summarize which outcomes were emphasized in prior research.

5. Studies using similar statistical analyses
   - Check for studies using similar approaches (small-sample analysis, longitudinal analysis, mixed models, GEE, Bayesian analysis, effect sizes, sensitivity analyses, etc.).
   - Evaluate whether the manuscript's statistical analyses are sufficient, innovative, or deficient relative to field standards.

6. Novelty Assessment
   Evaluate the manuscript's novelty from each of the following angles:

   - Novelty of theme
   - Novelty of participants / sample
   - Novelty of methods / intervention / survey approach
   - Novelty of outcomes / measures
   - Novelty of statistical analyses
   - Rarity of the data
   - Clinical / practical / societal significance
   - Theoretical contribution
   - International significance
   - Significance as data from Japan or a specific region

7. Overlap and Weakness Assessment
   - What has already been well-established in prior studies?
   - What aspects make it difficult for this manuscript to claim novelty?
   - Identify specific weaknesses regarding sample size, study design, statistical analysis, follow-up period, presence/absence of comparison groups, etc.

8. Fit with Target Journal
   - Check the target journal's scope, readership, and the profile of its published articles.
   - Where possible, check the impact factor, CiteScore, Scimago Journal Rank, quartile, and field rankings.
   - Assess whether the manuscript's novelty, methodological strength, and clinical/societal significance meet the journal's standards.
   - Indicate: "Strong fit" / "Moderate fit" / "Somewhat insufficient" / "Clearly insufficient."
   - If insufficient, suggest what could be strengthened to improve publishability.

9. Alternative Journal Candidates
   - If there are journals that might be a better fit, list candidates.
   - For each, briefly describe the scope, expected readership, approximate journal rank, and compatibility with the current manuscript.

10. Final Assessment
    Summarize using the following format:

    - Strongest novelty of this manuscript:
    - Supporting novelty of this manuscript:
    - Aspects where novelty is difficult to claim:
    - Fit with target journal:
    - Points to strengthen before submission:
    - Points to emphasize in the abstract or cover letter:
    - Overall judgment:

Provide as much specific reference information as possible in your output.
When citing references, include author names, year, title, journal name, volume, issue, pages, and DOI or URL to the extent available.
If evidence is uncertain, clearly state that it is uncertain.
"#;

const NOVELTY_DEEP_RESEARCH_PROMPT_CRITICAL: &str = r#"You are a research assistant specializing in literature surveys in medicine, psychology, and social sciences.
From a **critical standpoint**, rigorously verify whether the novelty claims of the manuscript below actually hold up.

The goal is not to take the manuscript's novelty claims at face value, but to critically examine "whether this can truly be called new."

【Manuscript Summary】
Use the following information for your investigation.

- Research Topic:
{research_topic}

- Objective:
{objective}

- Participants / Sample:
{sample_summary}

- Study Design:
{design}

- Intervention / Survey / Observation Details:
{methods_summary}

- Measures / Outcomes Used:
{measures}

- Statistical Analyses:
{statistics}

- Main Findings:
{findings}

- Contributions Claimed by Authors:
{claimed_contributions}

- Target Journal:
{target_journal}

---

Investigate the following perspectives, citing specific references wherever possible.

1. Are there studies that have already shown the same thing?
   - Search for studies reporting substantially the same results as this manuscript's main findings.
   - Pay particular attention to points the authors claim as "new" — check rigorously whether prior studies exist.

2. Are there studies with nearly identical participants or methods?
   - Search for studies with similar age groups, diseases/symptoms, sample sizes, study designs, interventions, and assessment measures.
   - If there are studies that are substantially equivalent to this manuscript, point them out specifically.

3. Aspects difficult to claim as novel
   - For each of theme, participants, methods, measures, and statistical analyses, identify points that "have already been sufficiently demonstrated in prior research."
   - Identify points the authors claim as "new" but which in reality are close to replication/confirmation of prior work.

4. Overlap with existing research
   - List specific prior studies that overlap with this manuscript.
   - Assess the degree of overlap (nearly identical / partially overlapping / similar but with some differences).

5. Weaknesses in sample size or study design
   - Is the sample size too small?
   - Are there fundamental weaknesses in the study design (lack of comparison group, inadequate randomization, short follow-up, unadjusted confounders, etc.)?

6. Weaknesses in statistical analyses
   - Are the statistical methods appropriate for the data structure?
   - Have corrections for multiple comparisons been applied?
   - Are there issues with interpretation of results (e.g., interpreting correlation as causation, downplaying non-significant results)?

7. Deficiencies relative to target journal standards
   - Compared to the target journal's typical published articles, are the sample size, study design rigor, and novelty level sufficient?
   - Predict issues that this journal's reviewers are likely to raise.

8. Points at risk of overclaiming
   - Predict points the authors may overclaim in the abstract or discussion.
   - Evaluate whether expressions like "first in the world," "significantly improved," or "groundbreaking method" would be justified.

9. Points likely to be targeted in peer review
   - List the problems reviewers would likely point out first.
   - Focus especially on points likely to be rejected in novelty-related comments.

10. Final Assessment
    Summarize using the following format:

    - Most questionable novelty claim:
    - Points clearly overlapping with prior research:
    - This manuscript's greatest methodological weakness:
    - Presence/absence of mismatch with target journal:
    - Risk of rejection in peer review (Low / Medium / High):
    - Minimum points to strengthen to avoid rejection:

Provide as much specific reference information as possible in your output.
When citing references, include author names, year, title, journal name, volume, issue, pages, and DOI or URL to the extent available.
If there is any decisive problem that "would lead to rejection without this," state it clearly.
If evidence is uncertain, clearly state that it is uncertain.
"#;

const JOURNAL_SEARCH_PROMPT_TEMPLATE: &str = r#"You are a research assistant helping to find suitable academic journals for a manuscript.

## Manuscript Information
- Research Topic: {research_topic}
- Objective: {objective}
- Sample: {sample_summary}
- Design: {design}
- Methods: {methods_summary}
- Findings: {findings}

## Journal Tier Estimation
{tier_estimation}

## Task
Based on the manuscript's topic, novelty level, and estimated journal tier above,
search for 5-10 REAL academic journals that would be good submission targets.
For each journal, provide:

1. **Journal Name** — full official name
2. **Publisher**
3. **Impact Factor** — current IF (e.g. "5.2") or "N/A" if not available
4. **Submission Fee** — typical APC or submission fee (e.g. "$2,000", "Free")
5. **Match Rate** — estimated fit percentage (e.g. "85%")
6. **Reason** — 1-2 sentences why this journal fits

Please format as a numbered list or table.
Use your web search capability to find current, accurate information.
"#;

fn jst_now_iso() -> String {
    let offset = FixedOffset::east_opt(9 * 3600).unwrap();
    Utc::now().with_timezone(&offset).to_rfc3339()
}

fn read_json_required(path: &Path, err_code: &str, missing_msg: &str) -> Value {
    if !path.is_file() {
        emit::fail(err_code, missing_msg);
    }
    let raw = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read {}: {}", path.display(), e)),
    };
    match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to parse {}: {}", path.display(), e)),
    }
}

fn update_project_timestamp(proj_path: &Path) {
    let raw = match fs::read_to_string(proj_path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read project.json: {}", e)),
    };
    let mut proj: Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to parse project.json: {}", e)),
    };
    if let Some(obj) = proj.as_object_mut() {
        obj.insert("updated_at".to_string(), json!(jst_now_iso()));
    }
    if let Err(e) = fs::write(proj_path, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to update project.json: {}", e));
    }
}

fn field_or(summary: &Value, key: &str, default: &str) -> String {
    summary
        .get(key)
        .and_then(|v| v.as_str())
        .map(String::from)
        .unwrap_or_else(|| default.to_string())
}

pub fn fill_deep_research_template(template: &str, summary: &Value, journal: &str) -> String {
    template
        .replace("{research_topic}", &field_or(summary, "research_topic", "（論文から抽出できませんでした）"))
        .replace("{objective}", &field_or(summary, "objective", "（論文から抽出できませんでした）"))
        .replace("{sample_summary}", &field_or(summary, "sample_summary", "（記載なし）"))
        .replace("{design}", &field_or(summary, "design", "（記載なし）"))
        .replace("{methods_summary}", &field_or(summary, "methods_summary", "（記載なし）"))
        .replace("{measures}", &field_or(summary, "measures", "（記載なし）"))
        .replace("{statistics}", &field_or(summary, "statistics", "（記載なし）"))
        .replace("{findings}", &field_or(summary, "findings", "（記載なし）"))
        .replace("{claimed_contributions}", &field_or(summary, "claimed_contributions", "（記載なし）"))
        .replace("{target_journal}", if journal.is_empty() { "（未指定）" } else { journal })
}

pub fn fill_journal_search_template(summary: &Value, tier_estimation: &str) -> String {
    JOURNAL_SEARCH_PROMPT_TEMPLATE
        .replace("{research_topic}", &field_or(summary, "research_topic", "（Not extracted）"))
        .replace("{objective}", &field_or(summary, "objective", "（Not extracted）"))
        .replace("{sample_summary}", &field_or(summary, "sample_summary", "（Not specified）"))
        .replace("{design}", &field_or(summary, "design", "（Not specified）"))
        .replace("{methods_summary}", &field_or(summary, "methods_summary", "（Not specified）"))
        .replace("{findings}", &field_or(summary, "findings", "（Not specified）"))
        .replace("{tier_estimation}", tier_estimation)
}

/// `novelty-deep-research-prompt`: Fill broad and/or critical Deep Research prompt templates.
pub fn cmd_novelty_deep_research_prompt(project_dir: &str, target_journal: &str, prompt_kind: &str) {
    let task_id = "novelty-deep-research-prompt";
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0}));

    if !matches!(prompt_kind, "broad" | "critical" | "both") {
        emit::fail(
            "INVALID_PROMPT_KIND",
            &format!("Invalid prompt-kind '{}'. Expected broad, critical, or both.", prompt_kind),
        );
    }

    let proj_root = Path::new(project_dir);
    let proj_path = proj_root.join("project.json");
    if !proj_path.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_summary", "percent": 20}));
    let out_dir = proj_root.join("outputs").join("novelty");
    let summary = read_json_required(
        &out_dir.join("novelty_summary.json"),
        "NO_NOVELTY_SUMMARY",
        "novelty_summary.json not found. Run novelty-summarize first.",
    );

    let journal_owned = if !target_journal.trim().is_empty() {
        target_journal.trim().to_string()
    } else {
        field_or(&summary, "target_journal", "").trim().to_string()
    };

    if let Err(e) = fs::create_dir_all(&out_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create outputs/novelty: {}", e));
    }

    let mut result = json!({
        "event": "done",
        "task": task_id,
        "message": format!("Deep Research prompt(s) generated: {}. Saved to outputs/novelty/.", prompt_kind),
    });

    if matches!(prompt_kind, "broad" | "both") {
        println!("{}", json!({"event": "progress", "task": task_id, "step": "fill_broad", "percent": 40}));
        let broad_text = fill_deep_research_template(NOVELTY_DEEP_RESEARCH_PROMPT_BROAD, &summary, &journal_owned);
        let broad_path = out_dir.join("deep_research_prompt_broad.md");
        if let Err(e) = fs::write(&broad_path, &broad_text) {
            emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", broad_path.display(), e));
        }
        if let Some(obj) = result.as_object_mut() {
            obj.insert("prompt_broad".to_string(), json!(broad_text));
            obj.insert("prompt_broad_length".to_string(), json!(broad_text.chars().count()));
            obj.insert("prompt_broad_path".to_string(), json!(broad_path.to_string_lossy().to_string()));
        }
    }

    if matches!(prompt_kind, "critical" | "both") {
        let pct = if prompt_kind == "both" { 60 } else { 40 };
        println!("{}", json!({"event": "progress", "task": task_id, "step": "fill_critical", "percent": pct}));
        let critical_text = fill_deep_research_template(NOVELTY_DEEP_RESEARCH_PROMPT_CRITICAL, &summary, &journal_owned);
        let critical_path = out_dir.join("deep_research_prompt_critical.md");
        if let Err(e) = fs::write(&critical_path, &critical_text) {
            emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", critical_path.display(), e));
        }
        if let Some(obj) = result.as_object_mut() {
            obj.insert("prompt_critical".to_string(), json!(critical_text));
            obj.insert("prompt_critical_length".to_string(), json!(critical_text.chars().count()));
            obj.insert("prompt_critical_path".to_string(), json!(critical_path.to_string_lossy().to_string()));
        }
    }

    update_project_timestamp(&proj_path);
    println!("{}", result);
}

/// `novelty-journal-search-prompt`: Fill journal search prompt template.
pub fn cmd_novelty_journal_search_prompt(project_dir: &str) {
    let task_id = "novelty-journal-search-prompt";
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0}));

    let proj_root = Path::new(project_dir);
    let proj_path = proj_root.join("project.json");
    if !proj_path.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_summary", "percent": 20}));
    let out_dir = proj_root.join("outputs").join("novelty");
    let summary = read_json_required(
        &out_dir.join("novelty_summary.json"),
        "NO_SUMMARY",
        "novelty_summary.json not found. Run phase 5 assessment first.",
    );

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_tier", "percent": 40}));
    let tier_path = out_dir.join("novelty_review_journal_tier.md");
    if !tier_path.is_file() {
        emit::fail(
            "NO_TIER",
            &format!("Journal tier estimation not found: {}. Run novelty-review-journal-tier first.", tier_path.display()),
        );
    }
    let tier_estimation = match fs::read_to_string(&tier_path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read {}: {}", tier_path.display(), e)),
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "fill_template", "percent": 60}));
    let prompt_text = fill_journal_search_template(&summary, &tier_estimation);

    println!("{}", json!({"event": "progress", "task": task_id, "step": "save", "percent": 80}));
    if let Err(e) = fs::create_dir_all(&out_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create outputs/novelty: {}", e));
    }
    let out_path = out_dir.join("novelty_journal_search_prompt.md");
    if let Err(e) = fs::write(&out_path, &prompt_text) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", out_path.display(), e));
    }

    update_project_timestamp(&proj_path);
    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "prompt_length": prompt_text.chars().count(),
            "message": "Journal search prompt generated. Saved to outputs/novelty/.",
        })
    );
}

/// `novelty-summarize`: Extract paper summary and multi-angle novelty candidates via LLM.
#[allow(clippy::too_many_arguments)]
pub fn cmd_novelty_summarize(
    project_dir: &str,
    target_journal: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    thinking_enabled: bool,
) {
    let task_id = "novelty-summarize";
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));

    let proj_root = Path::new(project_dir);
    let proj_path = proj_root.join("project.json");
    if !proj_path.is_file() {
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

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_inputs", "percent": 20, "slot": slot}));
    let manuscript_data = read_json_required(
        &proj_root.join("manuscript_full.json"),
        "NO_MANUSCRIPT_JSON",
        "manuscript_full.json not found. Run preprocess-docx first.",
    );

    let sections_dir = proj_root.join("sections");
    let section_map_path = sections_dir.join("section_map.json");
    let section_map = if section_map_path.is_file() {
        Some(read_json_required(&section_map_path, "READ_ERROR", "section_map.json missing"))
    } else {
        None
    };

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
            if let Some(entry) = smap
                .get("sections")
                .and_then(|v| v.as_array())
                .and_then(|arr| arr.iter().find(|s| s.get("name").and_then(|v| v.as_str()) == Some(name)))
            {
                if entry.get("has_subsections").and_then(|v| v.as_bool()) == Some(true) {
                    if let Some(rel) = entry.get("aggregated_text_path").and_then(|v| v.as_str()) {
                        if let Ok(agg) = fs::read_to_string(proj_root.join(rel)) {
                            let t = agg.trim();
                            if !t.is_empty() {
                                section_texts.insert(name.to_string(), t.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "building_prompt", "percent": 40, "slot": slot}));
    let system_prompt = r#"You are an expert assistant supporting pre-submission manuscript preparation.
Read the manuscript provided and summarize/analyze it from the perspectives below.

Important instructions:
- All responses must be in English.
- If information is not stated in the manuscript, mark it as "Not stated."
- When evaluating novelty, consider not only thematic novelty but also multiple angles: participants, methods, statistical analyses, data rarity, practical significance, etc.
- For each item, provide specific evidence by quoting from the manuscript text.
- Distinguish between contributions claimed by the authors and points you objectively find to be novel.
- For angles where no particular novelty is recognized, clearly state "No particular novelty is recognized."
- List 5–10 keywords useful for literature searching, in English.

Output in the following JSON format. Do NOT output any text other than JSON.

```json
{
  "research_topic": "Research topic (1–2 sentences)",
  "objective": "Research objective (1–2 sentences)",
  "sample_summary": "Summary of participants/sample (including age, sex, disease, setting, region, sample size)",
  "design": "Study design (RCT, cross-sectional, longitudinal, qualitative, mixed methods, etc.)",
  "methods_summary": "Summary of intervention/survey/observation methods",
  "measures": "List of measures/outcome indicators used",
  "statistics": "Statistical analysis methods used",
  "findings": "Main results (primary and secondary outcomes)",
  "claimed_contributions": "Contributions claimed by the authors",
  "novelty_theme": "Novelty assessment of theme with evidence",
  "novelty_sample": "Novelty assessment of participants/sample with evidence",
  "novelty_methods": "Novelty assessment of methods/intervention with evidence",
  "novelty_statistics": "Novelty assessment of statistical analyses with evidence",
  "novelty_data_rarity": "Assessment of data rarity with evidence",
  "novelty_practical_significance": "Assessment of practical/clinical/societal significance with evidence",
  "target_journal_fit": "Preliminary assessment of fit with target journal (only if journal name is specified)",
  "keywords_for_search": ["keyword1", "keyword2", "keyword3", "keyword4", "keyword5"]
}
```"#;

    let mut user_parts = vec!["# 論文原稿\n".to_string()];
    let journal_header = if !target_journal.trim().is_empty() {
        format!("\n## 投稿予定雑誌\n{}\n", target_journal.trim())
    } else {
        String::new()
    };
    if !section_texts.is_empty() {
        user_parts.push(journal_header);
        for (name, label) in [
            ("abstract", "抄録"),
            ("introduction", "はじめに"),
            ("aim_objective", "目的"),
            ("methods", "方法"),
            ("results", "結果"),
            ("discussion", "考察"),
            ("conclusion", "結論"),
        ] {
            if let Some(t) = section_texts.get(name) {
                user_parts.push(format!("## {}\n{}\n", label, t));
            }
        }
    } else if let Some(paras) = manuscript_data.get("paragraphs").and_then(|v| v.as_array()) {
        user_parts.push(journal_header);
        let full = paras
            .iter()
            .filter_map(|p| p.get("text").and_then(|v| v.as_str()))
            .collect::<Vec<_>>()
            .join("\n\n");
        user_parts.push(full);
    } else if let Some(ft) = manuscript_data.get("full_text").and_then(|v| v.as_str()) {
        user_parts.push(journal_header);
        user_parts.push(ft.to_string());
    }
    let mut user_message = user_parts.join("\n");
    if user_message.chars().count() > 120_000 {
        user_message = format!(
            "{}\n\n[本文は長すぎるため途中で切り捨てられました]",
            truncate_chars(&user_message, 120_000)
        );
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 60, "slot": slot, "model": model, "provider": provider}));
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let msgs = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": user_message}),
    ];
    let res = chat_completion(&prov, &msgs, 16_384, Some(0.0), 120, thinking_enabled);
    if !res.ok {
        log_llm_call(proj_root, task_id, slot, task_id, model, key_info, false, res.error.as_deref(), Some(res.latency_ms), None);
        emit::fail(
            "LLM_CONNECTION_FAILED",
            &format!("LLM call failed for {}: {}", slot, res.error.as_deref().unwrap_or("Unknown error")),
        );
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "parsing_response", "percent": 80, "slot": slot, "latency_ms": res.latency_ms, "usage": res.usage}));
    let raw = res.content.as_deref().unwrap_or("");
    let Some(parsed) = parse_llm_json(raw) else {
        let preview = truncate_chars(raw, 200);
        let detail = if raw.trim().is_empty() {
            "Model returned empty content (all 16384 tokens may have been consumed by reasoning). Try a higher max_tokens or a non-reasoning model."
        } else {
            "Model returned empty or invalid JSON content."
        };
        log_llm_call(proj_root, task_id, slot, task_id, model, key_info, false, Some("LLM_INVALID_JSON"), Some(res.latency_ms), None);
        emit::fail("LLM_INVALID_JSON", &format!("{} Content preview: {}", detail, preview));
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "save_output", "percent": 90, "slot": slot}));
    let mut output = serde_json::Map::new();
    output.insert("generated_at".to_string(), json!(jst_now_iso()));
    output.insert("model".to_string(), json!(res.model));
    output.insert("slot".to_string(), json!(slot));
    output.insert("target_journal".to_string(), json!(target_journal.trim()));
    if let Some(obj) = parsed.as_object() {
        for (k, v) in obj {
            output.insert(k.clone(), v.clone());
        }
    }

    let out_dir = proj_root.join("outputs").join("novelty");
    if let Err(e) = fs::create_dir_all(&out_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create outputs/novelty: {}", e));
    }
    let out_path = out_dir.join("novelty_summary.json");
    if let Err(e) = fs::write(&out_path, serde_json::to_string_pretty(&Value::Object(output)).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to write novelty_summary.json: {}", e));
    }
    log_llm_call(proj_root, task_id, slot, task_id, model, key_info, true, None, Some(res.latency_ms), res.usage.as_ref());
    update_project_timestamp(&proj_path);

    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "model": res.model,
            "latency_ms": res.latency_ms,
            "message": "Novelty summary generated successfully.",
        })
    );
}

/// `novelty-journal-search-translate`: Translate Reason column of journal candidates table to Japanese.
#[allow(clippy::too_many_arguments)]
pub fn cmd_novelty_journal_search_translate(
    project_dir: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    thinking_enabled: bool,
    temperature: Option<f64>,
) {
    let task_id = "novelty-journal-search-translate";
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));

    let proj_root = Path::new(project_dir);
    let proj_path = proj_root.join("project.json");
    if !proj_path.is_file() {
        emit::fail("NO_PROJECT", &format!("project.json not found: {}", proj_path.display()));
    }
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("NO_API_KEY", "No API key provided.");
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_inputs", "percent": 10, "slot": slot}));
    let novelty_dir = proj_root.join("outputs").join("novelty");
    let en_path = novelty_dir.join("novelty_find_journals_merged.md");
    if !en_path.is_file() {
        emit::fail(
            "NO_TABLE",
            &format!("Journal candidates table not found: {}. Run novelty-find-journals or novelty-journal-search-parse first.", en_path.display()),
        );
    }
    let en_table = match fs::read_to_string(&en_path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read {}: {}", en_path.display(), e)),
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 30, "slot": slot}));
    let system_prompt = r#"You are a translation assistant. You will receive a Markdown table of journal candidates.

TASK:
- Translate ONLY the "Reason" column (the last column of the table) to Japanese.
- Keep ALL other columns (Journal Name, Publisher, IF, Submission Fee, Match) exactly as they are in English.
- Preserve the exact Markdown table format — pipe characters, alignment row, everything.
- Do NOT add any explanation, notes, or extra text before or after the table.
- Output ONLY the translated Markdown table."#;

    let mut user_message = format!("# Journal Candidates Table (English)\n\n{}", en_table);
    if user_message.chars().count() > 80_000 {
        user_message = format!(
            "{}\n\n[Content truncated due to length]",
            truncate_chars(&user_message, 80_000)
        );
    }

    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let temp = temperature.unwrap_or(if thinking_enabled { 0.1 } else { 0.0 });
    let msgs = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": user_message}),
    ];
    let res = chat_completion(&prov, &msgs, 8192, Some(temp), 120, thinking_enabled);
    if !res.ok {
        emit::fail("LLM_CONNECTION_FAILED", &format!("LLM call failed: {}", res.error.as_deref().unwrap_or("Unknown error")));
    }
    let content = res.content.as_deref().unwrap_or("").trim().to_string();
    if content.is_empty() {
        emit::fail("LLM_EMPTY", "LLM returned empty response for table translation.");
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "save", "percent": 80, "slot": slot}));
    let ja_path = novelty_dir.join("novelty_find_journals_merged_ja.md");
    if let Err(e) = fs::write(&ja_path, &content) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", ja_path.display(), e));
    }
    log_llm_call(proj_root, task_id, slot, task_id, model, "key=provided", true, None, Some(res.latency_ms), res.usage.as_ref());
    update_project_timestamp(&proj_path);

    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "model": res.model,
            "message": "Journal table Reason column translated to Japanese.",
        })
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fill_deep_research_and_journal_search_templates() {
        let summary = json!({
            "research_topic": "Sleep quality",
            "objective": "Measure effect",
            "findings": "Improved sleep",
        });
        let broad = fill_deep_research_template(NOVELTY_DEEP_RESEARCH_PROMPT_BROAD, &summary, "Nature");
        assert!(broad.contains("Sleep quality"));
        assert!(broad.contains("Nature"));
        assert!(broad.contains("（記載なし）"));
        assert!(!broad.contains("{research_topic}"));

        let js = fill_journal_search_template(&summary, "Q1-Q2 journals");
        assert!(js.contains("Sleep quality"));
        assert!(js.contains("Q1-Q2 journals"));
        assert!(!js.contains("{tier_estimation}"));
    }
}
