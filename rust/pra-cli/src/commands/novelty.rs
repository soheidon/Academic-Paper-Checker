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

/// `novelty-merge-research`: Merge two Deep Research results (A and B) via LLM.
#[allow(clippy::too_many_arguments)]
pub fn cmd_novelty_merge_research(
    project_dir: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    thinking_enabled: bool,
) {
    let task_id = "novelty-merge-research";
    let proj_root = Path::new(project_dir);
    let out_dir = proj_root.join("outputs").join("novelty");
    if let Err(e) = fs::create_dir_all(&out_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create outputs/novelty: {}", e));
    }
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0}));

    let proj_path = proj_root.join("project.json");
    if !proj_path.is_file() {
        emit::fail("NO_PROJECT", "project.json not found. Run init-project first.");
    }
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail(
            "NO_API_KEY",
            &format!(
                "No API key found for slot '{}'. Provide --api-key or --api-key-env, or set PRA_LLM_KEY_{} in the environment.",
                slot,
                slot.to_uppercase()
            ),
        );
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_inputs", "percent": 10}));
    let summary = read_json_required(
        &out_dir.join("novelty_summary.json"),
        "NO_NOVELTY_SUMMARY",
        "novelty_summary.json not found. Run novelty-summarize first.",
    );
    let dr_a = fs::read_to_string(out_dir.join("deep_research_a.txt")).unwrap_or_default();
    let dr_b = fs::read_to_string(out_dir.join("deep_research_b.txt")).unwrap_or_default();
    let meta = {
        let p = out_dir.join("deep_research_meta.json");
        if p.is_file() {
            Some(read_json_required(&p, "READ_ERROR", "deep_research_meta.json unreadable"))
        } else {
            None
        }
    };
    let jp = {
        let p = proj_root.join("journal_profile.json");
        if p.is_file() {
            Some(read_json_required(&p, "READ_ERROR", "journal_profile.json unreadable"))
        } else {
            None
        }
    };

    let has_a = !dr_a.trim().is_empty();
    let has_b = !dr_b.trim().is_empty();
    if !has_a && !has_b {
        emit::fail(
            "NO_DR_RESULTS",
            "Neither deep_research_a.txt nor deep_research_b.txt found. Save at least one Deep Research result first.",
        );
    }
    let dr_count = usize::from(has_a) + usize::from(has_b);

    println!("{}", json!({"event": "progress", "task": task_id, "step": "llm_call", "percent": 30}));
    let msgs = crate::novelty_prompts::build_novelty_merge_messages(
        &summary,
        &dr_a,
        &dr_b,
        meta.as_ref(),
        jp.as_ref(),
    );
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let res = chat_completion(&prov, &msgs, 8192, Some(0.0), 120, thinking_enabled);
    if !res.ok {
        log_llm_call(proj_root, task_id, slot, task_id, model, "key=provided", false, res.error.as_deref(), Some(res.latency_ms), None);
        emit::fail("LLM_CONNECTION_FAILED", &format!("LLM call failed for {}: {}", slot, res.error.as_deref().unwrap_or("Unknown error")));
    }

    let raw = res.content.as_deref().unwrap_or("");
    println!("{}", json!({"event": "progress", "task": task_id, "step": "save", "percent": 80}));
    let md_path = out_dir.join("deep_research_merged.md");
    if let Err(e) = fs::write(&md_path, raw) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", md_path.display(), e));
    }

    let mut merged_json = serde_json::Map::new();
    merged_json.insert("raw_markdown".to_string(), json!(raw));
    merged_json.insert("deep_research_count".to_string(), json!(dr_count));
    if let Some(fence_pos) = raw.find("```json") {
        let rest = &raw[fence_pos..];
        if let Some(nl) = rest.find('\n') {
            let after = &rest[nl + 1..];
            if let Some(end) = after.find("```") {
                if let Ok(Value::Object(parsed_obj)) = serde_json::from_str::<Value>(after[..end].trim()) {
                    for (k, v) in parsed_obj {
                        merged_json.insert(k, v);
                    }
                }
            }
        }
    }
    let json_path = out_dir.join("deep_research_merged.json");
    if let Err(e) = fs::write(&json_path, serde_json::to_string_pretty(&Value::Object(merged_json)).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", json_path.display(), e));
    }

    let now = jst_now_iso();
    let mut proj = read_json_required(&proj_path, "READ_ERROR", "project.json missing");
    if let Some(obj) = proj.as_object_mut() {
        let nov = obj.entry("novelty").or_insert_with(|| json!({}));
        if let Some(nov_obj) = nov.as_object_mut() {
            nov_obj.insert("merge_research_at".to_string(), json!(now));
        }
        obj.insert("updated_at".to_string(), json!(now));
    }
    if let Err(e) = fs::write(&proj_path, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to update project.json: {}", e));
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "content": raw,
            "merged_path": md_path.to_string_lossy().to_string(),
            "merged_json_path": json_path.to_string_lossy().to_string(),
            "deep_research_count": dr_count,
            "message": format!("Merged {} Deep Research result(s).", dr_count),
        })
    );
}

/// `novelty-assess`: Assess novelty using Deep Research results and journal profile.
#[allow(clippy::too_many_arguments)]
pub fn cmd_novelty_assess(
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
    let task_id = "novelty-assess";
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

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_inputs", "percent": 20, "slot": slot}));
    let out_dir = proj_root.join("outputs").join("novelty");
    let summary = read_json_required(
        &out_dir.join("novelty_summary.json"),
        "NO_NOVELTY_SUMMARY",
        "novelty_summary.json not found. Run novelty-summarize first.",
    );

    let mut dr_text = String::new();
    let mut dr_count = 0usize;
    let merged_path = out_dir.join("deep_research_merged.md");
    if merged_path.is_file() {
        dr_text = fs::read_to_string(&merged_path).unwrap_or_default();
        dr_count = 2;
    } else {
        let dr_a_path = out_dir.join("deep_research_a.txt");
        let dr_b_path = out_dir.join("deep_research_b.txt");
        if dr_a_path.is_file() {
            dr_text.push_str(&fs::read_to_string(&dr_a_path).unwrap_or_default());
            dr_count += 1;
        }
        if dr_b_path.is_file() {
            if !dr_text.is_empty() {
                dr_text.push_str("\n\n---\n\n");
            }
            dr_text.push_str(&fs::read_to_string(&dr_b_path).unwrap_or_default());
            dr_count += 1;
        }
        let legacy_path = out_dir.join("deep_research_input.txt");
        if dr_count == 0 && legacy_path.is_file() {
            dr_text = fs::read_to_string(&legacy_path).unwrap_or_default();
            dr_count = 1;
        }
    }

    let jp = {
        let p = proj_root.join("journal_profile.json");
        if p.is_file() {
            Some(read_json_required(&p, "READ_ERROR", "journal_profile.json unreadable"))
        } else {
            None
        }
    };

    let mut journal = if !target_journal.trim().is_empty() {
        target_journal.trim().to_string()
    } else {
        field_or(&summary, "target_journal", "").trim().to_string()
    };
    if journal.is_empty() {
        if let Some(j) = jp.as_ref().and_then(|v| v.get("journal_name")).and_then(|v| v.as_str()) {
            journal = j.trim().to_string();
        }
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "building_prompt", "percent": 40, "slot": slot}));
    let msgs = crate::novelty_prompts::build_novelty_assessment_messages(
        &summary,
        &dr_text,
        jp.as_ref(),
        dr_count,
        &journal,
    );
    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 60, "slot": slot, "model": model, "provider": provider}));
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let res = chat_completion(&prov, &msgs, 8192, Some(0.0), 120, thinking_enabled);
    if !res.ok {
        log_llm_call(proj_root, task_id, slot, task_id, model, "key=provided", false, res.error.as_deref(), Some(res.latency_ms), None);
        emit::fail("LLM_CONNECTION_FAILED", &format!("LLM call failed for {}: {}", slot, res.error.as_deref().unwrap_or("Unknown error")));
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "save_output", "percent": 90, "slot": slot, "latency_ms": res.latency_ms, "usage": res.usage}));
    let content = res.content.as_deref().unwrap_or("");
    if let Err(e) = fs::create_dir_all(&out_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create outputs/novelty: {}", e));
    }
    let out_path = out_dir.join("novelty_assessment.md");
    if let Err(e) = fs::write(&out_path, content) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", out_path.display(), e));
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
            "content": content,
            "content_length": content.chars().count(),
            "latency_ms": res.latency_ms,
            "message": "Novelty assessment generated successfully.",
        })
    );
}

/// `novelty-achievement`: Evaluate whether the manuscript actually achieves its claimed novelty.
#[allow(clippy::too_many_arguments)]
pub fn cmd_novelty_achievement(
    project_dir: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    thinking_enabled: bool,
) {
    let task_id = "novelty-achievement";
    let proj_root = Path::new(project_dir);
    let out_dir = proj_root.join("outputs").join("novelty");
    if let Err(e) = fs::create_dir_all(&out_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create outputs/novelty: {}", e));
    }
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));

    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("MISSING_API_KEY", "No API key provided.");
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_novelty", "percent": 10, "slot": slot}));
    let summary = read_json_required(
        &out_dir.join("novelty_summary.json"),
        "NO_NOVELTY_SUMMARY",
        "novelty_summary.json not found. Run novelty-summarize first.",
    );
    let assessment_path = out_dir.join("novelty_assessment.md");
    if !assessment_path.is_file() {
        emit::fail("NO_NOVELTY_ASSESSMENT", "novelty_assessment.md not found. Run novelty-assess first.");
    }
    let assessment = match fs::read_to_string(&assessment_path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read novelty_assessment.md: {}", e)),
    };
    let abstract_text = fs::read_to_string(proj_root.join("sections").join("abstract.txt")).ok();

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_checks", "percent": 20, "slot": slot}));
    let mut check_findings = Vec::new();
    for (check_name, label_ja) in [
        ("expression", "表現 (Expression)"),
        ("methods_stats", "方法・統計 (Methods & Statistics)"),
        ("logic_argument", "論理・主張 (Logic & Argument)"),
    ] {
        let mp = proj_root.join("outputs").join(check_name).join("merged.section.json");
        if !mp.is_file() {
            continue;
        }
        let merged = read_json_required(&mp, "READ_ERROR", "merged.section.json unreadable");
        let findings: Vec<Value> = merged
            .get("comments")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter(|c| c.get("severity").and_then(|v| v.as_str()) == Some("major"))
                    .map(|c| {
                        let issue = c.get("issue").and_then(|v| v.as_str()).unwrap_or("");
                        json!({
                            "comment_id": c.get("comment_id").and_then(|v| v.as_str()).unwrap_or(""),
                            "issue": truncate_chars(issue, 300),
                            "section": c.get("location").and_then(|l| l.get("section")).and_then(|v| v.as_str()).unwrap_or("N/A"),
                            "category": c.get("category").and_then(|v| v.as_str()).unwrap_or(""),
                            "confidence": c.get("confidence").and_then(|v| v.as_str()).unwrap_or(""),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        check_findings.push(json!({
            "check_name": check_name,
            "label_ja": label_ja,
            "findings": findings,
        }));
    }
    if check_findings.is_empty() {
        emit::fail(
            "NO_CHECK_DATA",
            "No merged.section.json files found for expression, methods_stats, or logic_argument. Run merge-section for at least one of these check types first.",
        );
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_journal", "percent": 30, "slot": slot}));
    let journal_path = out_dir.join("novelty_find_journals_merged.json");
    let top_journal = if journal_path.is_file() {
        let jdata = read_json_required(&journal_path, "READ_ERROR", "novelty_find_journals_merged.json unreadable");
        let arr = if jdata.is_array() {
            jdata.as_array().cloned().unwrap_or_default()
        } else {
            jdata.get("journals").and_then(|v| v.as_array()).cloned().unwrap_or_default()
        };
        arr.first().map(|top| {
            json!({
                "journal_name": top.get("journal_name").and_then(|v| v.as_str()).unwrap_or("Unknown"),
                "impact_factor": top.get("impact_factor").cloned().unwrap_or_else(|| json!("N/A")),
                "rationale": top.get("rationale").and_then(|v| v.as_str()).unwrap_or(""),
            })
        })
    } else {
        None
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "building_prompt", "percent": 40, "slot": slot}));
    let msgs = crate::novelty_prompts::build_novelty_achievement_messages(
        &summary,
        &assessment,
        &check_findings,
        top_journal.as_ref(),
        abstract_text.as_deref(),
    );
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 60, "slot": slot, "model": model, "provider": provider}));
    let (max_tok, timeout_sec) = if thinking_enabled { (16_384u64, 300u64) } else { (8_192u64, 120u64) };
    let res = chat_completion(&prov, &msgs, max_tok, Some(0.0), timeout_sec, thinking_enabled);
    if !res.ok {
        emit::fail("LLM_CALL_FAILED", &format!("LLM call failed: {}", res.error.as_deref().unwrap_or("Unknown error")));
    }

    let content = res.content.as_deref().unwrap_or("");
    println!("{}", json!({"event": "progress", "task": task_id, "step": "save", "percent": 90, "slot": slot, "latency_ms": res.latency_ms}));
    let out_path = out_dir.join("novelty_achievement.md");
    if let Err(e) = fs::write(&out_path, content) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", out_path.display(), e));
    }

    let proj_path = proj_root.join("project.json");
    if proj_path.is_file() {
        let now = jst_now_iso();
        let mut proj = read_json_required(&proj_path, "READ_ERROR", "project.json missing");
        if let Some(obj) = proj.as_object_mut() {
            let nov = obj.entry("novelty").or_insert_with(|| json!({}));
            if let Some(nov_obj) = nov.as_object_mut() {
                nov_obj.insert("achievement_at".to_string(), json!(now));
            }
            obj.insert("updated_at".to_string(), json!(now));
        }
        if let Err(e) = fs::write(&proj_path, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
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
            "content": content,
            "content_length": content.chars().count(),
            "has_journal": top_journal.is_some(),
            "check_count": check_findings.len(),
            "message": "Novelty achievement evaluation generated.",
        })
    );
}

fn extract_md_table(llm_response: &str) -> String {
    if let Some(start) = llm_response.find("```json") {
        let search_from = start + 7;
        if let Some(rel_close) = llm_response[search_from..].find("```") {
            let after_json = llm_response[search_from + rel_close + 3..].trim();
            if !after_json.is_empty() {
                return after_json.to_string();
            }
        }
    }
    llm_response.to_string()
}

fn update_journal_search_status(proj_root: &Path, method: &str) {
    let status_dir = proj_root.join("status");
    if let Err(e) = fs::create_dir_all(&status_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create status dir: {}", e));
    }
    let status_path = status_dir.join("task_status.json");
    let mut task_status = if status_path.is_file() {
        read_json_required(&status_path, "READ_ERROR", "task_status.json unreadable")
    } else {
        json!({})
    };
    if let Some(root) = task_status.as_object_mut() {
        let fj = root
            .entry("checks")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .and_then(|c| c.entry("novelty").or_insert_with(|| json!({})).as_object_mut())
            .and_then(|n| n.entry("find_journals").or_insert_with(|| json!({})).as_object_mut());
        if let Some(fj_obj) = fj {
            fj_obj.insert("merged".to_string(), json!("done"));
            fj_obj.insert("method".to_string(), json!(method));
        }
    }
    if let Err(e) = fs::write(
        &status_path,
        serde_json::to_string_pretty(&task_status).unwrap_or_default(),
    ) {
        emit::fail("WRITE_ERROR", &format!("Failed to update task_status.json: {}", e));
    }
}

fn normalize_journal_list(parsed: Value) -> Result<Vec<Value>, String> {
    match parsed {
        Value::Array(arr) => Ok(arr),
        Value::Object(map) => {
            for key in ["journals", "results", "candidates", "ranked"] {
                if let Some(Value::Array(arr)) = map.get(key) {
                    return Ok(arr.clone());
                }
            }
            Ok(vec![Value::Object(map)])
        }
        other => Err(format!("Expected JSON array, got {}", match other {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            _ => "unknown",
        })),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_novelty_review_comment_candidates(
    project_dir: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    thinking_enabled: bool,
) {
    let task_id = "novelty-review-comment-candidates";
    let proj_root = Path::new(project_dir);
    let out_dir = proj_root.join("outputs").join("novelty");
    if let Err(e) = fs::create_dir_all(&out_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create outputs/novelty: {}", e));
    }
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));
    let proj_path = proj_root.join("project.json");
    if !proj_path.is_file() {
        emit::fail("NO_PROJECT", "project.json not found.");
    }
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("NO_API_KEY", &format!("No API key for slot '{}'.", slot));
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_inputs", "percent": 20, "slot": slot}));
    let summary = read_json_required(
        &out_dir.join("novelty_summary.json"),
        "NO_NOVELTY_SUMMARY",
        "novelty_summary.json not found.",
    );
    let assessment_path = out_dir.join("novelty_assessment.md");
    if !assessment_path.is_file() {
        emit::fail("NO_NOVELTY_ASSESSMENT", "novelty_assessment.md not found.");
    }
    let assessment = match fs::read_to_string(&assessment_path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read novelty_assessment.md: {}", e)),
    };
    let jp_path = proj_root.join("journal_profile.json");
    let journal_profile = if jp_path.is_file() {
        Some(read_json_required(&jp_path, "READ_ERROR", "journal_profile.json unreadable"))
    } else {
        None
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "building_prompt", "percent": 40, "slot": slot}));
    let msgs = crate::novelty_prompts::build_novelty_comment_candidates_messages(
        &summary,
        &assessment,
        journal_profile.as_ref(),
    );
    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 60, "slot": slot, "model": model, "provider": provider}));
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let res = chat_completion(&prov, &msgs, 8_192, Some(0.0), 120, thinking_enabled);
    if !res.ok {
        log_llm_call(proj_root, task_id, slot, "", model, "key=provided", false, res.error.as_deref(), Some(res.latency_ms), None);
        emit::fail("LLM_CONNECTION_FAILED", &format!("LLM call failed: {}", res.error.as_deref().unwrap_or("Unknown error")));
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "parsing", "percent": 80, "slot": slot, "latency_ms": res.latency_ms}));
    let Some(parsed) = parse_llm_json(res.content.as_deref().unwrap_or("")) else {
        emit::fail("LLM_INVALID_JSON", "Failed to parse candidates JSON.");
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "save", "percent": 90, "slot": slot}));
    let out_path = out_dir.join("novelty_review_comment_candidates.json");
    if let Err(e) = fs::write(&out_path, serde_json::to_string_pretty(&parsed).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", out_path.display(), e));
    }

    let now = jst_now_iso();
    let mut proj = read_json_required(&proj_path, "READ_ERROR", "project.json missing");
    if let Some(obj) = proj.as_object_mut() {
        let nov = obj.entry("novelty").or_insert_with(|| json!({}));
        if let Some(nov_obj) = nov.as_object_mut() {
            nov_obj.insert("comment_candidates_at".to_string(), json!(now));
        }
        obj.insert("updated_at".to_string(), json!(now));
    }
    if let Err(e) = fs::write(&proj_path, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to update project.json: {}", e));
    }

    let cand_count = parsed.get("candidates").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "model": res.model,
            "content": serde_json::to_string(&parsed).unwrap_or_default(),
            "candidate_count": cand_count,
            "message": format!("Generated {} review comment candidates.", cand_count),
        })
    );
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_novelty_review_comment_compose(
    project_dir: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    language: &str,
    selected_ids: &str,
    thinking_enabled: bool,
) {
    let task_id = "novelty-review-comment-compose";
    if !matches!(language, "ja" | "en" | "both") {
        emit::fail("INVALID_LANGUAGE", &format!("Unsupported language: {}", language));
    }
    let proj_root = Path::new(project_dir);
    let out_dir = proj_root.join("outputs").join("novelty");
    if let Err(e) = fs::create_dir_all(&out_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create outputs/novelty: {}", e));
    }
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));
    let proj_path = proj_root.join("project.json");
    if !proj_path.is_file() {
        emit::fail("NO_PROJECT", "project.json not found.");
    }
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("NO_API_KEY", &format!("No API key for slot '{}'.", slot));
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_inputs", "percent": 20, "slot": slot}));
    let all_candidates = read_json_required(
        &out_dir.join("novelty_review_comment_candidates.json"),
        "NO_CANDIDATES",
        "novelty_review_comment_candidates.json not found.",
    );
    let candidates = all_candidates
        .get("candidates")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let filtered: Vec<Value> = if !selected_ids.trim().is_empty() {
        let ids: Vec<&str> = selected_ids.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
        candidates
            .into_iter()
            .filter(|c| c.get("id").and_then(|v| v.as_str()).is_some_and(|id| ids.contains(&id)))
            .collect()
    } else {
        candidates
            .into_iter()
            .filter(|c| matches!(c.get("recommendation").and_then(|v| v.as_str()), Some("high" | "medium")))
            .collect()
    };
    if filtered.is_empty() {
        emit::fail("NO_SELECTED_CANDIDATES", "No candidates match the selection criteria.");
    }
    let selected_json = serde_json::to_string_pretty(&json!({"candidates": filtered})).unwrap_or_default();
    let jp_path = proj_root.join("journal_profile.json");
    let journal_profile = if jp_path.is_file() {
        Some(read_json_required(&jp_path, "READ_ERROR", "journal_profile.json unreadable"))
    } else {
        None
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "building_prompt", "percent": 40, "slot": slot}));
    let msgs = crate::novelty_prompts::build_novelty_comment_compose_messages(
        &selected_json,
        language,
        journal_profile.as_ref(),
    );
    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 60, "slot": slot, "model": model, "provider": provider}));
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let res = chat_completion(&prov, &msgs, 8_192, Some(0.0), 120, thinking_enabled);
    if !res.ok {
        log_llm_call(proj_root, task_id, slot, "", model, "key=provided", false, res.error.as_deref(), Some(res.latency_ms), None);
        emit::fail("LLM_CONNECTION_FAILED", &format!("LLM call failed: {}", res.error.as_deref().unwrap_or("Unknown error")));
    }

    let content = res.content.as_deref().unwrap_or("");
    println!("{}", json!({"event": "progress", "task": task_id, "step": "save", "percent": 90, "slot": slot}));
    let out_path = out_dir.join("novelty_review_comment_final.md");
    if let Err(e) = fs::write(&out_path, content) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", out_path.display(), e));
    }

    let now = jst_now_iso();
    let mut proj = read_json_required(&proj_path, "READ_ERROR", "project.json missing");
    if let Some(obj) = proj.as_object_mut() {
        let nov = obj.entry("novelty").or_insert_with(|| json!({}));
        if let Some(nov_obj) = nov.as_object_mut() {
            nov_obj.insert("comment_compose_at".to_string(), json!(now));
        }
        obj.insert("updated_at".to_string(), json!(now));
    }
    if let Err(e) = fs::write(&proj_path, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to update project.json: {}", e));
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "model": res.model,
            "content": content,
            "content_length": content.chars().count(),
            "selected_count": filtered.len(),
            "language": language,
            "message": format!("Composed review comment from {} candidates ({}).", filtered.len(), language),
        })
    );
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_novelty_review_comment_auto(
    project_dir: &str,
    slot: &str,
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    api_key_env: Option<&str>,
    language: &str,
    thinking_enabled: bool,
) {
    let task_id = "novelty-review-comment-auto";
    if !matches!(language, "ja" | "en" | "both") {
        emit::fail("INVALID_LANGUAGE", &format!("Unsupported language: {}", language));
    }
    let proj_root = Path::new(project_dir);
    let out_dir = proj_root.join("outputs").join("novelty");
    if let Err(e) = fs::create_dir_all(&out_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create outputs/novelty: {}", e));
    }
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));
    let proj_path = proj_root.join("project.json");
    if !proj_path.is_file() {
        emit::fail("NO_PROJECT", "project.json not found.");
    }
    let Some(resolved_key) = resolve_llm_api_key(api_key, api_key_env, slot) else {
        emit::fail("NO_API_KEY", &format!("No API key for slot '{}'.", slot));
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_inputs", "percent": 10, "slot": slot}));
    let summary = read_json_required(
        &out_dir.join("novelty_summary.json"),
        "NO_NOVELTY_SUMMARY",
        "novelty_summary.json not found.",
    );
    let assessment_path = out_dir.join("novelty_assessment.md");
    if !assessment_path.is_file() {
        emit::fail("NO_NOVELTY_ASSESSMENT", "novelty_assessment.md not found.");
    }
    let assessment = match fs::read_to_string(&assessment_path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read novelty_assessment.md: {}", e)),
    };
    let jp_path = proj_root.join("journal_profile.json");
    let journal_profile = if jp_path.is_file() {
        Some(read_json_required(&jp_path, "READ_ERROR", "journal_profile.json unreadable"))
    } else {
        None
    };

    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    println!("{}", json!({"event": "progress", "task": task_id, "step": "generating_candidates", "percent": 30, "slot": slot, "model": model}));
    let cand_msgs = crate::novelty_prompts::build_novelty_comment_candidates_messages(
        &summary,
        &assessment,
        journal_profile.as_ref(),
    );
    let cand_res = chat_completion(&prov, &cand_msgs, 8_192, Some(0.0), 120, thinking_enabled);
    if !cand_res.ok {
        log_llm_call(proj_root, task_id, slot, "", model, "key=provided", false, cand_res.error.as_deref(), Some(cand_res.latency_ms), None);
        emit::fail("LLM_CONNECTION_FAILED", &format!("Candidate generation failed: {}", cand_res.error.as_deref().unwrap_or("Unknown")));
    }
    let Some(parsed) = parse_llm_json(cand_res.content.as_deref().unwrap_or("")) else {
        emit::fail("LLM_INVALID_JSON", "Failed to parse candidates JSON.");
    };
    let cand_path = out_dir.join("novelty_review_comment_candidates.json");
    if let Err(e) = fs::write(&cand_path, serde_json::to_string_pretty(&parsed).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", cand_path.display(), e));
    }

    let all_cands = parsed.get("candidates").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let cand_count = all_cands.len();
    println!("{}", json!({"event": "progress", "task": task_id, "step": "composing", "percent": 70, "slot": slot, "candidate_count": cand_count}));
    let mut selected: Vec<Value> = all_cands
        .iter()
        .filter(|c| matches!(c.get("recommendation").and_then(|v| v.as_str()), Some("high" | "medium")))
        .cloned()
        .collect();
    if selected.is_empty() {
        selected = all_cands;
    }
    let selected_json = serde_json::to_string_pretty(&json!({"candidates": selected})).unwrap_or_default();
    let comp_msgs = crate::novelty_prompts::build_novelty_comment_compose_messages(
        &selected_json,
        language,
        journal_profile.as_ref(),
    );
    let comp_res = chat_completion(&prov, &comp_msgs, 8_192, Some(0.0), 120, thinking_enabled);
    if !comp_res.ok {
        log_llm_call(proj_root, task_id, slot, "", model, "key=provided", false, comp_res.error.as_deref(), Some(comp_res.latency_ms), None);
        emit::fail("LLM_CONNECTION_FAILED", &format!("Compose failed: {}", comp_res.error.as_deref().unwrap_or("Unknown")));
    }

    let content = comp_res.content.as_deref().unwrap_or("");
    println!("{}", json!({"event": "progress", "task": task_id, "step": "save", "percent": 90, "slot": slot}));
    let out_path = out_dir.join("novelty_review_comment_auto.md");
    if let Err(e) = fs::write(&out_path, content) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", out_path.display(), e));
    }

    let now = jst_now_iso();
    let mut proj = read_json_required(&proj_path, "READ_ERROR", "project.json missing");
    if let Some(obj) = proj.as_object_mut() {
        let nov = obj.entry("novelty").or_insert_with(|| json!({}));
        if let Some(nov_obj) = nov.as_object_mut() {
            nov_obj.insert("comment_auto_at".to_string(), json!(now));
        }
        obj.insert("updated_at".to_string(), json!(now));
    }
    if let Err(e) = fs::write(&proj_path, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to update project.json: {}", e));
    }

    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "model": comp_res.model,
            "content": content,
            "content_length": content.chars().count(),
            "candidate_count": cand_count,
            "selected_count": selected.len(),
            "language": language,
            "message": format!("Auto-generated review comment from {}/{} candidates ({}).", selected.len(), cand_count, language),
        })
    );
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_novelty_review_journal_fit(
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
    let task_id = "novelty-review-journal-fit";
    let proj_root = Path::new(project_dir);
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));
    let proj_path = proj_root.join("project.json");
    let mut proj = read_json_required(&proj_path, "NO_PROJECT", &format!("project.json not found: {}", proj_path.display()));
    let resolved_key = resolve_llm_api_key(api_key, api_key_env, slot).unwrap_or_default();

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_inputs", "percent": 10, "slot": slot}));
    let novelty_dir = proj_root.join("outputs").join("novelty");
    let summary = read_json_required(
        &novelty_dir.join("novelty_summary.json"),
        "NO_NOVELTY_SUMMARY",
        "novelty_summary.json not found. Run novelty-summarize first.",
    );
    let assessment_path = novelty_dir.join("novelty_assessment.md");
    if !assessment_path.is_file() {
        emit::fail("NO_NOVELTY_ASSESSMENT", "novelty_assessment.md not found. Run novelty-assess first.");
    }
    let assessment = match fs::read_to_string(&assessment_path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read novelty_assessment.md: {}", e)),
    };
    let jp_path = proj_root.join("journal_profile.json");
    let journal_profile = if jp_path.is_file() {
        Some(read_json_required(&jp_path, "READ_ERROR", "journal_profile.json unreadable"))
    } else {
        None
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "building_prompt", "percent": 30, "slot": slot}));
    let msgs = crate::novelty_prompts::build_novelty_review_journal_fit_messages(
        &summary,
        &assessment,
        journal_profile.as_ref(),
    );
    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 60, "slot": slot, "model": model}));
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let res = chat_completion(&prov, &msgs, 8_192, Some(temperature.unwrap_or(0.0)), 120, thinking_enabled);
    if !res.ok {
        log_llm_call(proj_root, task_id, slot, "", model, "key=provided", false, res.error.as_deref(), Some(res.latency_ms), None);
        emit::fail("LLM_CONNECTION_FAILED", &format!("LLM call failed: {}", res.error.as_deref().unwrap_or("Unknown error")));
    }
    let content = res.content.as_deref().unwrap_or("").trim().to_string();
    if content.is_empty() {
        emit::fail("EMPTY_RESPONSE", "LLM returned empty response.");
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "save_output", "percent": 90, "slot": slot}));
    if let Err(e) = fs::create_dir_all(&novelty_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create outputs/novelty: {}", e));
    }
    if let Err(e) = fs::write(novelty_dir.join("novelty_review_journal_fit.md"), &content) {
        emit::fail("WRITE_ERROR", &format!("Failed to write novelty_review_journal_fit.md: {}", e));
    }
    log_llm_call(proj_root, task_id, slot, "", model, "key=provided", true, None, Some(res.latency_ms), None);
    if let Some(obj) = proj.as_object_mut() {
        obj.insert("updated_at".to_string(), json!(jst_now_iso()));
    }
    if let Err(e) = fs::write(&proj_path, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to update project.json: {}", e));
    }
    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "model": res.model,
            "content": content,
            "content_length": content.chars().count(),
            "message": "Journal fit assessment generated.",
        })
    );
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_novelty_review_universal(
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
    let task_id = "novelty-review-universal";
    let proj_root = Path::new(project_dir);
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));
    let proj_path = proj_root.join("project.json");
    let mut proj = read_json_required(&proj_path, "NO_PROJECT", &format!("project.json not found: {}", proj_path.display()));
    let resolved_key = resolve_llm_api_key(api_key, api_key_env, slot).unwrap_or_default();

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_inputs", "percent": 10, "slot": slot}));
    let novelty_dir = proj_root.join("outputs").join("novelty");
    let summary = read_json_required(
        &novelty_dir.join("novelty_summary.json"),
        "NO_NOVELTY_SUMMARY",
        "novelty_summary.json not found. Run novelty-summarize first.",
    );
    let assessment_path = novelty_dir.join("novelty_assessment.md");
    if !assessment_path.is_file() {
        emit::fail("NO_NOVELTY_ASSESSMENT", "novelty_assessment.md not found. Run novelty-assess first.");
    }
    let assessment = match fs::read_to_string(&assessment_path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read novelty_assessment.md: {}", e)),
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "building_prompt", "percent": 30, "slot": slot}));
    let msgs = crate::novelty_prompts::build_novelty_review_universal_messages(&summary, &assessment);
    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 60, "slot": slot, "model": model}));
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let res = chat_completion(&prov, &msgs, 8_192, Some(temperature.unwrap_or(0.0)), 120, thinking_enabled);
    if !res.ok {
        log_llm_call(proj_root, task_id, slot, "", model, "key=provided", false, res.error.as_deref(), Some(res.latency_ms), None);
        emit::fail("LLM_CONNECTION_FAILED", &format!("LLM call failed: {}", res.error.as_deref().unwrap_or("Unknown error")));
    }
    let content = res.content.as_deref().unwrap_or("").trim().to_string();
    if content.is_empty() {
        emit::fail("EMPTY_RESPONSE", "LLM returned empty response.");
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "save_output", "percent": 90, "slot": slot}));
    if let Err(e) = fs::create_dir_all(&novelty_dir) {
        emit::fail("WRITE_ERROR", &format!("Failed to create outputs/novelty: {}", e));
    }
    if let Err(e) = fs::write(novelty_dir.join("novelty_review_universal.md"), &content) {
        emit::fail("WRITE_ERROR", &format!("Failed to write novelty_review_universal.md: {}", e));
    }
    log_llm_call(proj_root, task_id, slot, "", model, "key=provided", true, None, Some(res.latency_ms), None);
    if let Some(obj) = proj.as_object_mut() {
        obj.insert("updated_at".to_string(), json!(jst_now_iso()));
    }
    if let Err(e) = fs::write(&proj_path, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to update project.json: {}", e));
    }
    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "model": res.model,
            "content": content,
            "content_length": content.chars().count(),
            "message": "Universal thematic novelty assessment generated.",
        })
    );
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_novelty_review_journal_tier(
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
    let task_id = "novelty-review-journal-tier";
    let proj_root = Path::new(project_dir);
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));
    let proj_path = proj_root.join("project.json");
    let mut proj = read_json_required(&proj_path, "NO_PROJECT", &format!("project.json not found: {}", proj_path.display()));
    let resolved_key = resolve_llm_api_key(api_key, api_key_env, slot).unwrap_or_default();

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_inputs", "percent": 10, "slot": slot}));
    let novelty_dir = proj_root.join("outputs").join("novelty");
    let summary_path = novelty_dir.join("novelty_summary.json");
    let summary = read_json_required(
        &summary_path,
        "NO_SUMMARY",
        &format!("Novelty summary not found: {}. Run phase 5 assessment first.", summary_path.display()),
    );
    let assess_path = novelty_dir.join("novelty_assessment.md");
    if !assess_path.is_file() {
        emit::fail("NO_ASSESSMENT", &format!("Novelty assessment not found: {}. Run phase 5 assessment first.", assess_path.display()));
    }
    let assessment = match fs::read_to_string(&assess_path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read novelty_assessment.md: {}", e)),
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 30, "slot": slot}));
    let msgs = crate::novelty_prompts::build_novelty_review_journal_tier_messages(&summary, &assessment);
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let temp = temperature.unwrap_or(if thinking_enabled { 0.1 } else { 0.0 });
    let res = chat_completion(&prov, &msgs, 8_192, Some(temp), 120, thinking_enabled);
    if !res.ok {
        emit::fail("LLM_CONNECTION_FAILED", &format!("LLM call failed: {}", res.error.as_deref().unwrap_or("Unknown error")));
    }
    let content = res.content.as_deref().unwrap_or("").trim().to_string();

    println!("{}", json!({"event": "progress", "task": task_id, "step": "save", "percent": 60, "slot": slot}));
    if let Err(e) = fs::write(novelty_dir.join("novelty_review_journal_tier.md"), &content) {
        emit::fail("WRITE_ERROR", &format!("Failed to write novelty_review_journal_tier.md: {}", e));
    }
    log_llm_call(proj_root, task_id, slot, "", model, "key=provided", true, None, Some(res.latency_ms), None);
    if let Some(obj) = proj.as_object_mut() {
        obj.insert("updated_at".to_string(), json!(jst_now_iso()));
    }
    if let Err(e) = fs::write(&proj_path, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to update project.json: {}", e));
    }
    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "model": res.model,
            "content": content,
            "content_length": content.chars().count(),
            "message": "Journal tier estimation generated.",
        })
    );
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_novelty_find_journals(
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
    let task_id = "novelty-find-journals";
    let proj_root = Path::new(project_dir);
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));
    let proj_path = proj_root.join("project.json");
    let mut proj = read_json_required(&proj_path, "NO_PROJECT", &format!("project.json not found: {}", proj_path.display()));
    let resolved_key = resolve_llm_api_key(api_key, api_key_env, slot).unwrap_or_default();

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_inputs", "percent": 10, "slot": slot}));
    let novelty_dir = proj_root.join("outputs").join("novelty");
    let summary_path = novelty_dir.join("novelty_summary.json");
    let summary = read_json_required(
        &summary_path,
        "NO_SUMMARY",
        &format!("Novelty summary not found: {}. Run phase 5 assessment first.", summary_path.display()),
    );
    let tier_path = novelty_dir.join("novelty_review_journal_tier.md");
    if !tier_path.is_file() {
        emit::fail("NO_TIER", &format!("Journal tier estimation not found: {}. Run novelty-review-journal-tier first.", tier_path.display()));
    }
    let tier_estimation = match fs::read_to_string(&tier_path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read novelty_review_journal_tier.md: {}", e)),
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 30, "slot": slot}));
    let msgs = crate::novelty_prompts::build_novelty_find_journals_messages(&summary, &tier_estimation);
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let temp = temperature.unwrap_or(if thinking_enabled { 0.1 } else { 0.0 });
    let res = chat_completion(&prov, &msgs, 16_384, Some(temp), 180, thinking_enabled);
    if !res.ok {
        emit::fail("LLM_CONNECTION_FAILED", &format!("LLM call failed: {}", res.error.as_deref().unwrap_or("Unknown error")));
    }
    let content = res.content.as_deref().unwrap_or("").trim().to_string();
    if content.is_empty() {
        emit::fail("LLM_EMPTY", "LLM returned empty response for journal search.");
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "parsing", "percent": 70, "slot": slot}));
    let Some(parsed_val) = parse_llm_json(&content) else {
        emit::fail("LLM_PARSE_FAILED", "Failed to parse LLM response as JSON. The model may have returned an unsupported format.");
    };
    let parsed_list = match normalize_journal_list(parsed_val) {
        Ok(list) => list,
        Err(msg) => emit::fail("LLM_FORMAT", &msg),
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "save", "percent": 85, "slot": slot}));
    if let Err(e) = fs::write(
        novelty_dir.join("novelty_find_journals_merged.json"),
        serde_json::to_string_pretty(&parsed_list).unwrap_or_default(),
    ) {
        emit::fail("WRITE_ERROR", &format!("Failed to write novelty_find_journals_merged.json: {}", e));
    }
    let md_content = extract_md_table(&content);
    if let Err(e) = fs::write(novelty_dir.join("novelty_find_journals_merged.md"), &md_content) {
        emit::fail("WRITE_ERROR", &format!("Failed to write novelty_find_journals_merged.md: {}", e));
    }
    update_journal_search_status(proj_root, "internal");
    log_llm_call(proj_root, task_id, slot, "", model, "key=provided", true, None, Some(res.latency_ms), None);
    if let Some(obj) = proj.as_object_mut() {
        obj.insert("updated_at".to_string(), json!(jst_now_iso()));
    }
    if let Err(e) = fs::write(&proj_path, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to update project.json: {}", e));
    }
    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "model": res.model,
            "count": parsed_list.len(),
            "message": format!("Journal search complete ({} candidates).", parsed_list.len()),
        })
    );
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_novelty_journal_search_parse(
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
    let task_id = "novelty-journal-search-parse";
    let proj_root = Path::new(project_dir);
    println!("{}", json!({"event": "progress", "task": task_id, "step": "validate", "percent": 0, "slot": slot}));
    let proj_path = proj_root.join("project.json");
    let mut proj = read_json_required(&proj_path, "NO_PROJECT", &format!("project.json not found: {}", proj_path.display()));
    let resolved_key = resolve_llm_api_key(api_key, api_key_env, slot).unwrap_or_default();

    println!("{}", json!({"event": "progress", "task": task_id, "step": "load_inputs", "percent": 10, "slot": slot}));
    let novelty_dir = proj_root.join("outputs").join("novelty");
    let summary_path = novelty_dir.join("novelty_summary.json");
    let summary = read_json_required(
        &summary_path,
        "NO_SUMMARY",
        &format!("Novelty summary not found: {}. Run phase 5 assessment first.", summary_path.display()),
    );
    let tier_path = novelty_dir.join("novelty_review_journal_tier.md");
    if !tier_path.is_file() {
        emit::fail("NO_TIER", &format!("Journal tier estimation not found: {}. Run novelty-review-journal-tier first.", tier_path.display()));
    }
    let tier_estimation = match fs::read_to_string(&tier_path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read novelty_review_journal_tier.md: {}", e)),
    };
    let result_a_path = novelty_dir.join("novelty_journal_search_result_a.txt");
    if !result_a_path.is_file() {
        emit::fail("NO_RESULT_A", &format!("External AI result A not found: {}. Paste the external AI's response and save first.", result_a_path.display()));
    }
    let external_results_a = match fs::read_to_string(&result_a_path) {
        Ok(c) => c,
        Err(e) => emit::fail("READ_ERROR", &format!("Failed to read novelty_journal_search_result_a.txt: {}", e)),
    };
    let result_b_path = novelty_dir.join("novelty_journal_search_result_b.txt");
    let external_results_b = if result_b_path.is_file() {
        let s = match fs::read_to_string(&result_b_path) {
            Ok(c) => c,
            Err(e) => emit::fail("READ_ERROR", &format!("Failed to read novelty_journal_search_result_b.txt: {}", e)),
        };
        println!("{}", json!({"event": "progress", "task": task_id, "step": "loaded_b", "percent": 25, "slot": slot}));
        s
    } else {
        String::new()
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "calling_llm", "percent": 30, "slot": slot}));
    let msgs = crate::novelty_prompts::build_journal_search_parse_messages(
        &summary,
        &tier_estimation,
        &external_results_a,
        &external_results_b,
    );
    let prov = LlmProvider::new(slot, provider, base_url, model, &resolved_key);
    let temp = temperature.unwrap_or(if thinking_enabled { 0.1 } else { 0.0 });
    let res = chat_completion(&prov, &msgs, 16_384, Some(temp), 180, thinking_enabled);
    if !res.ok {
        emit::fail("LLM_CONNECTION_FAILED", &format!("LLM call failed: {}", res.error.as_deref().unwrap_or("Unknown error")));
    }
    let content = res.content.as_deref().unwrap_or("").trim().to_string();
    if content.is_empty() {
        emit::fail("LLM_EMPTY", "LLM returned empty response for journal parse.");
    }

    println!("{}", json!({"event": "progress", "task": task_id, "step": "parsing", "percent": 70, "slot": slot}));
    let Some(parsed_val) = parse_llm_json(&content) else {
        emit::fail("LLM_PARSE_FAILED", "Failed to parse LLM response as JSON. The model may have returned an unsupported format.");
    };
    let parsed_list = match normalize_journal_list(parsed_val) {
        Ok(list) => list,
        Err(msg) => emit::fail("LLM_FORMAT", &msg),
    };

    println!("{}", json!({"event": "progress", "task": task_id, "step": "save", "percent": 85, "slot": slot}));
    let json_path = novelty_dir.join("novelty_find_journals_merged.json");
    if let Err(e) = fs::write(&json_path, serde_json::to_string_pretty(&parsed_list).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", json_path.display(), e));
    }
    let md_content = extract_md_table(&content);
    let md_path = novelty_dir.join("novelty_find_journals_merged.md");
    if let Err(e) = fs::write(&md_path, &md_content) {
        emit::fail("WRITE_ERROR", &format!("Failed to write {}: {}", md_path.display(), e));
    }
    update_journal_search_status(proj_root, "external");
    log_llm_call(proj_root, task_id, slot, "", model, "key=provided", true, None, Some(res.latency_ms), None);
    if let Some(obj) = proj.as_object_mut() {
        obj.insert("updated_at".to_string(), json!(jst_now_iso()));
    }
    if let Err(e) = fs::write(&proj_path, serde_json::to_string_pretty(&proj).unwrap_or_default()) {
        emit::fail("WRITE_ERROR", &format!("Failed to update project.json: {}", e));
    }
    println!(
        "{}",
        json!({
            "event": "done",
            "task": task_id,
            "slot": slot,
            "model": res.model,
            "count": parsed_list.len(),
            "json_path": json_path.display().to_string(),
            "md_path": md_path.display().to_string(),
            "message": format!("Journal parse complete ({} ranked candidates).", parsed_list.len()),
        })
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_md_table_and_normalize_journal_list() {
        let resp = "```json\n[{\"journal_name\":\"Nature\"}]\n```\n\n| # | Journal Name |\n|---|---|\n| 1 | Nature |";
        let tbl = extract_md_table(resp);
        assert!(tbl.starts_with("| # | Journal Name |"));
        assert_eq!(extract_md_table("no fence here"), "no fence here");

        let list = normalize_journal_list(json!({"journals": [{"journal_name": "A"}]})).unwrap();
        assert_eq!(list.len(), 1);
        let list2 = normalize_journal_list(json!({"journal_name": "B"})).unwrap();
        assert_eq!(list2.len(), 1);
        assert!(normalize_journal_list(json!("bad")).is_err());
    }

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
