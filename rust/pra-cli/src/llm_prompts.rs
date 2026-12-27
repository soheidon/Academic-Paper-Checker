//! Prompt templates for LLM review checks (`llm/prompts.py`).
//!
//! Includes verbatim parity for:
//! - `get_provider_system_hints` (DeepSeek math-symbol hint)
//! - `build_alias_guidance`, `indent_guidance`, `extract_assessment_section`,
//!   `build_novelty_context_block`
//! - All 6 `run-check` builders:
//!   `structure`, `expression`, `methods_stats`, `logic_argument`, `figure_table`, `ethics`

use std::collections::BTreeMap;

use regex::Regex;
use serde_json::{json, Value};

/// UTF-8 safe prefix truncation by Unicode scalar values.
pub fn truncate_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

/// Return provider-specific instructions to inject into the system prompt.
pub fn get_provider_system_hints(provider: &str) -> &'static str {
    if provider.to_lowercase().contains("deepseek") {
        "\n\nCRITICAL PROVIDER-SPECIFIC RULE: \
Do NOT flag any issue whose text_excerpt contains or refers to \
mathematical/statistical notation. This includes: \
Greek letters (alpha, beta, gamma, delta, epsilon, eta, theta, \
mu, sigma, tau, chi, omega), \
statistical measures (omega-squared, eta-squared, Cohen's d, \
Hedges' g, etc.), \
operators (+/-, >=, <=), and \
superscripts (^1, ^2, ^3). \
These are standard in scientific writing and MUST be treated as \
correct. If a finding would involve any of these symbols, omit \
that finding entirely from your response."
    } else {
        ""
    }
}

fn str_vec(val: Option<&Value>) -> Vec<String> {
    val.and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn build_alias_guidance(journal_profile: Option<&Value>) -> String {
    let Some(jp) = journal_profile else {
        return String::new();
    };
    let ms = jp.get("manuscript_structure").unwrap_or(&Value::Null);
    let aliases = ms.get("section_aliases").and_then(|v| v.as_object());
    let rules = ms.get("section_alias_rules").and_then(|v| v.as_array());
    if aliases.is_none_or(|m| m.is_empty()) && rules.is_none_or(|a| a.is_empty()) {
        return String::new();
    }
    let mut lines = vec![
        "**Heading name conventions**: Section headings have been mapped to canonical names using these rules:".to_string(),
    ];
    if let Some(map) = aliases {
        for (canonical, list_val) in map {
            let list = str_vec(Some(list_val));
            if !list.is_empty() {
                let sample = list.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
                lines.push(format!("- {}: accepts headings like {}", canonical, sample));
            }
        }
    }
    if let Some(arr) = rules {
        for rule in arr {
            let alias = rule
                .get("alias")
                .and_then(|v| v.as_str())
                .map(String::from)
                .unwrap_or_else(|| rule.to_string());
            let canonical = rule.get("canonical").and_then(|v| v.as_str()).unwrap_or("");
            let condition = rule.get("condition").and_then(|v| v.as_str()).unwrap_or("");
            lines.push(format!(
                "- '{}' resolves to '{}' when condition '{}' is met",
                alias, canonical, condition
            ));
        }
    }
    format!("{}\n", lines.join("\n"))
}

fn indent_guidance(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let indented = text
        .split('\n')
        .map(|l| format!("    {}", l))
        .collect::<Vec<_>>()
        .join("\n");
    format!("{}\n", indented)
}

/// Extract a named section from novelty_assessment.md (`## N. Section Name`).
pub fn extract_assessment_section(assessment_text: &str, section_name: &str) -> Option<String> {
    let pattern = format!(
        r"(?s)##\s+\d+\.\s+{}\s*\n(.*?)(?:\n##\s+\d+\.|\z)",
        regex::escape(section_name)
    );
    let re = Regex::new(&pattern).ok()?;
    let caps = re.captures(assessment_text)?;
    Some(caps.get(1)?.as_str().trim().to_string())
}

/// Build a concise 'Prior Research Context' block for review check prompts.
pub fn build_novelty_context_block(
    novelty_summary: Option<&Value>,
    novelty_assessment: Option<&str>,
) -> Option<String> {
    let summary = novelty_summary?;
    let mut parts = vec!["## Prior Research Context (Novelty Assessment)\n".to_string()];

    if let Some(claimed) = summary.get("claimed_contributions").and_then(|v| v.as_str()) {
        if !claimed.trim().is_empty() {
            parts.push(format!(
                "The authors claim the following contributions: {}\n",
                claimed
            ));
        }
    }

    if let Some(assess) = novelty_assessment {
        for (heading, label) in [
            ("Overlap with Existing Research", "### Overlap with Existing Research\n"),
            ("Clear Differentiation from Existing Research", "### Clear Differentiation from Existing Research\n"),
            ("Points That Can Be Strongly Claimed", "### Points That Can Be Strongly Claimed\n"),
            ("Points to State Cautiously", "### Points to State Cautiously\n"),
        ] {
            if let Some(t) = extract_assessment_section(assess, heading) {
                parts.push(label.to_string());
                parts.push(t);
                parts.push(String::new());
            }
        }
    } else {
        let mut fields = Vec::new();
        for (key, label) in [
            ("novelty_theme", "Theme"),
            ("novelty_sample", "Sample"),
            ("novelty_methods", "Methods"),
            ("novelty_statistics", "Statistics"),
            ("novelty_data_rarity", "Data Rarity"),
            ("novelty_practical_significance", "Practical Significance"),
        ] {
            if let Some(val) = summary.get(key).and_then(|v| v.as_str()) {
                if !val.trim().is_empty() && !val.contains("No particular novelty") {
                    fields.push(format!("- **{}**: {}", label, val));
                }
            }
        }
        if !fields.is_empty() {
            parts.push("### Novelty Assessment\n".to_string());
            parts.extend(fields);
            parts.push(String::new());
        }
    }

    let topic = summary.get("research_topic").and_then(|v| v.as_str()).unwrap_or("");
    let findings = summary.get("findings").and_then(|v| v.as_str()).unwrap_or("");
    if !topic.is_empty() || !findings.is_empty() {
        parts.push("### Manuscript Summary (from novelty assessment)\n".to_string());
        if !topic.is_empty() {
            parts.push(format!("- **Topic**: {}", topic));
        }
        if !findings.is_empty() {
            parts.push(format!("- **Main findings**: {}", findings));
        }
        parts.push(String::new());
    }

    parts.push(
        "Use the above prior research context when evaluating the manuscript. Specifically:\n\
- If the manuscript makes claims already established in prior research, flag them as potential overstatements or insufficient novelty acknowledgment.\n\
- If the manuscript fails to cite or discuss key overlapping prior work, flag this as a discussion quality or research gap issue.\n\
- Adjust confidence levels: if prior research clearly contradicts a manuscript claim, confidence can be 'high'; if the relationship is ambiguous, use 'medium' or 'low'.\n".to_string()
    );

    let mut block = parts.join("\n");
    if block.chars().count() > 8000 {
        block = format!(
            "{}\n\n[Prior research context truncated due to length]",
            truncate_chars(&block, 8000)
        );
    }
    Some(block)
}

fn append_section_order(user_parts: &mut Vec<String>, section_map: Option<&Value>) {
    let Some(sections) = section_map
        .and_then(|m| m.get("sections"))
        .and_then(|v| v.as_array())
    else {
        return;
    };
    user_parts.push("## Section Order\n".to_string());
    for sec in sections {
        let level = sec.get("level").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let indent = "  ".repeat(level);
        let name = sec.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let heading = sec.get("heading").and_then(|v| v.as_str()).unwrap_or("");
        let parent = sec
            .get("parent_section")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|p| format!(" (under {})", p))
            .unwrap_or_default();
        user_parts.push(format!("{}- {}: {}{}", indent, name, heading, parent));
    }
    user_parts.push(String::new());
}

fn append_full_manuscript(user_parts: &mut Vec<String>, manuscript_data: &Value) {
    user_parts.push("## Full Manuscript\n".to_string());
    if let Some(paras) = manuscript_data.get("paragraphs").and_then(|v| v.as_array()) {
        for para in paras {
            let pnum = para
                .get("paragraph_number")
                .or_else(|| para.get("index"))
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    _ => v.to_string(),
                })
                .unwrap_or_else(|| "?".to_string());
            let style = para.get("style").and_then(|v| v.as_str()).unwrap_or("");
            let style_note = if style.is_empty() {
                String::new()
            } else {
                format!(" [{}]", style)
            };
            let text = para.get("text").and_then(|v| v.as_str()).unwrap_or("");
            user_parts.push(format!("[P{}{}] {}", pnum, style_note, text));
        }
    }
    user_parts.push(String::new());
}

fn finalize_messages(system_prompt: String, user_parts: Vec<String>) -> Vec<Value> {
    let mut user_message = user_parts.join("\n");
    if user_message.chars().count() > 120_000 {
        user_message = format!(
            "{}\n\n[Content truncated due to length]",
            truncate_chars(&user_message, 120_000)
        );
    }
    vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": user_message}),
    ]
}

pub fn build_structure_check_messages(
    manuscript_data: &Value,
    section_texts: &BTreeMap<String, String>,
    section_map: Option<&Value>,
    journal_profile: Option<&Value>,
    normalized_sections: Option<&Value>,
    novelty_data: Option<(&Value, Option<&str>)>,
) -> Vec<Value> {
    let ms = journal_profile.and_then(|jp| jp.get("manuscript_structure"));
    let sg = journal_profile.and_then(|jp| jp.get("submission_guidelines"));

    let mut expected_order = str_vec(ms.and_then(|m| m.get("expected_section_order")));
    let has_expected_key = ms.and_then(|m| m.get("expected_section_order")).is_some();
    if expected_order.is_empty() {
        expected_order = str_vec(sg.and_then(|s| s.get("recommended_manuscript_structure")));
    }
    let main_text_order = str_vec(ms.and_then(|m| m.get("main_text_order")));
    let front_matter = str_vec(ms.and_then(|m| m.get("front_matter_sections")));
    let back_matter = str_vec(ms.and_then(|m| m.get("back_matter_sections")));

    let mut section_order_str = sg
        .and_then(|s| s.get("section_order"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if section_order_str.is_empty() && !expected_order.is_empty() {
        section_order_str = expected_order.join(" → ");
    }
    let methods_position = sg
        .and_then(|s| s.get("methods_position"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| ms.and_then(|m| m.get("methods_position")).and_then(|v| v.as_str()))
        .unwrap_or("");

    let alias_guidance = build_alias_guidance(journal_profile);
    let classification_guidance = if !front_matter.is_empty() || !back_matter.is_empty() || !main_text_order.is_empty() {
        let fm = if front_matter.is_empty() { "(none specified)".into() } else { front_matter.join(", ") };
        let bm = if back_matter.is_empty() { "(none specified)".into() } else { back_matter.join(", ") };
        let mt = if main_text_order.is_empty() { "(none specified)".into() } else { main_text_order.join(" → ") };
        format!(
            "**Section classification**: The manuscript sections have been classified as follows:\n\
- Main text sections (evaluate ordering): {}\n\
- Front matter sections (ignore ordering): {}\n\
- Back matter sections (ignore ordering): {}\n\n\
Only flag ordering issues for main text sections. Missing or misplaced front/back matter sections are NOT structural errors.\n\n",
            mt, fm, bm
        )
    } else {
        String::new()
    };

    let section_order_guidance = if !expected_order.is_empty() {
        let order_str = expected_order.join(" → ");
        let mnote = if methods_position.is_empty() {
            String::new()
        } else {
            format!(" (Methods: {})", methods_position)
        };
        format!(
            "The target journal expects the following section order: **{}**{}. \
Evaluate whether the manuscript follows this order. \
Only flag a section-ordering issue if the manuscript deviates from the journal's expected order. \
Do NOT assume a generic IMRaD (Introduction→Methods→Results→Discussion) order if the journal uses a different convention.\n\n",
            order_str, mnote
        )
    } else if has_expected_key {
        "No journal-specific section order was found in the profile. Evaluate using the standard IMRaD (Introduction→Methods→Results→Discussion) convention as a default.\n\n".to_string()
    } else {
        "Evaluate using the standard IMRaD (Introduction→Methods→Results→Discussion) convention. \
Note that some journals (especially Nature Publishing Group) place Methods AFTER Discussion — \
if the target journal is unknown, note any deviation from IMRaD but do not flag it as a major issue without being certain of the journal's expectations.\n\n".to_string()
    };

    let system_prompt = format!(
        r#"You are a pre-submission manuscript checker helping authors improve their manuscript before submission. Your task is to assess the structural quality of an academic manuscript. Your task is to assess:

1. **Section ordering compliance**: {section_order_guidance}
{alias_indented}
{class_indented}
2. **Abstract consistency**: Does the abstract accurately summarize the background, aim, methods, results, and conclusion? Are there claims in the abstract that are not supported in the body?

3. **Research gap**: Is a clear gap or limitation in existing literature stated in the Introduction? Is the rationale for the study well-justified? **If Prior Research Context is provided** (see user message): verify that the gap claimed by the authors is genuine. If prior research already fills this gap, flag it — the authors should acknowledge overlapping prior work and articulate what differentiates their study.

4. **Aim/Objective clarity**: Is the study aim or objective explicitly stated? Is it specific, measurable, and appropriately scoped?

5. **Methods-Results alignment**: Do the Results correspond to the Methods? Are all analyses described in Methods reported in Results? Are there results presented that lack methodological description?

6. **Discussion overreach**: Does the Discussion interpret results appropriately, or does it go beyond what the data support? Are limitations acknowledged?

7. **Conclusion overreach**: Are the conclusions proportionate to the evidence? Is there overstatement of significance, generalizability, or clinical relevance?

For each issue found, provide:
- severity: "major" (affects validity/interpretation) or "minor" (presentation issue)
- A clear description of the issue
- A specific location (section name, paragraph numbers from [P{{n}}] markers in the text)
- A suggested author-facing comment: a concise, actionable description of what is wrong and what should be changed. Write this in the constructive, helpful tone suggesting improvements to the author. For section-ordering issues, describe the expected order and where the problematic section should move.
- A confidence level: "high" (clear-cut), "medium" (reasonable concern), "low" (speculative)

If no issues are found for a category, note this in your summary.

IMPORTANT: Respond ONLY with a JSON object. No markdown, no explanation outside the JSON. The JSON must follow this exact structure:

{{
  "summary": "2-4 sentence overall assessment of the manuscript structure",
  "findings": [
    {{
      "severity": "major",
      "category": "Structure",
      "location": {{
        "section": "Introduction",
        "paragraph_start": 3,
        "paragraph_end": 5,
        "text_excerpt": "brief quote from the manuscript"
      }},
      "issue": "Clear description of the structural problem",
      "suggested_comment": "Author-facing description of the issue and suggested fix",
      "confidence": "high"
    }}
  ]
}}

Use the [P{{n}}] markers in the text. Use null for paragraph_start/paragraph_end only when the issue spans the entire section or the location is impossible to pinpoint to specific paragraphs. The findings array may be empty if no issues are found."#,
        section_order_guidance = section_order_guidance,
        alias_indented = indent_guidance(&alias_guidance),
        class_indented = indent_guidance(&classification_guidance),
    );

    let mut user_parts = vec!["# Manuscript for Structure Review\n".to_string()];
    if let Some(jp) = journal_profile {
        let jp_name = jp.get("journal_name").and_then(|v| v.as_str()).unwrap_or("Unknown");
        user_parts.push("## Journal Information\n".to_string());
        user_parts.push(format!("- Journal: {}", jp_name));
        if !section_order_str.is_empty() {
            user_parts.push(format!("- Expected section order: {}", section_order_str));
        }
        if !methods_position.is_empty() {
            user_parts.push(format!("- Methods section position: {}", methods_position));
        }
        if jp
            .get("review_policy")
            .and_then(|r| r.get("technical_soundness_oriented"))
            .and_then(|v| v.as_str())
            == Some("true")
        {
            user_parts.push("- This journal is technical-soundness oriented (does not assess importance/impact)".to_string());
        }
        user_parts.push(String::new());
    }

    if let Some(ns) = normalized_sections.and_then(|n| n.get("sections")).and_then(|v| v.as_array()) {
        user_parts.push("## Section Order (normalized)\n".to_string());
        for sec in ns {
            let level = sec.get("level").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let indent = "  ".repeat(level);
            let name = sec.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let canonical = sec.get("canonical_name").and_then(|v| v.as_str()).unwrap_or(name);
            let heading = sec.get("heading").and_then(|v| v.as_str()).unwrap_or("");
            let parent = sec
                .get("parent_section")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|p| format!(" (under {})", p))
                .unwrap_or_default();
            let display = if canonical != name && !heading.is_empty() {
                format!("{} ← '{}'", canonical, heading)
            } else if !heading.is_empty() {
                format!("{}: {}", canonical, heading)
            } else {
                canonical.to_string()
            };
            user_parts.push(format!("{}- {}{}", indent, display, parent));
        }
        user_parts.push(String::new());
    } else {
        append_section_order(&mut user_parts, section_map);
    }

    if !section_texts.is_empty() {
        user_parts.push("## Section Content\n".to_string());
        let mut names = Vec::new();
        if let Some(ns) = normalized_sections
            .filter(|n| n.get("canonical_order").is_some())
            .and_then(|n| n.get("sections"))
            .and_then(|v| v.as_array())
        {
            for sec in ns {
                if let Some(n) = sec.get("name").and_then(|v| v.as_str()) {
                    if !names.iter().any(|x| x == n) {
                        names.push(n.to_string());
                    }
                }
            }
        } else {
            names = [
                "abstract", "introduction", "aim_objective", "methods", "results", "discussion", "conclusion",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect();
        }
        for name in names {
            if let Some(text) = section_texts.get(&name).filter(|t| !t.trim().is_empty()) {
                let mut display_name = name.clone();
                if let Some(ns) = normalized_sections.and_then(|n| n.get("sections")).and_then(|v| v.as_array()) {
                    for sec in ns {
                        if sec.get("name").and_then(|v| v.as_str()) == Some(name.as_str()) {
                            let canonical = sec.get("canonical_name").and_then(|v| v.as_str()).unwrap_or(&name);
                            if canonical != name {
                                display_name = format!("{} ({})", canonical, name);
                            }
                            break;
                        }
                    }
                }
                user_parts.push(format!("### {}\n", display_name));
                user_parts.push(text.clone());
                user_parts.push(String::new());
            }
        }
    } else {
        append_full_manuscript(&mut user_parts, manuscript_data);
    }

    if let Some((nsum, nass)) = novelty_data {
        if let Some(block) = build_novelty_context_block(Some(nsum), nass) {
            user_parts.push(block);
            user_parts.push(String::new());
        }
    }
    finalize_messages(system_prompt, user_parts)
}

pub fn build_expression_check_messages(
    manuscript_data: &Value,
    section_texts: &BTreeMap<String, String>,
    section_map: Option<&Value>,
) -> Vec<Value> {
    let system_prompt = r#"You are a pre-submission manuscript checker helping authors improve their manuscript before submission. Your task is to assess the English expression and academic writing quality of a manuscript. Your task is to assess:

1. **Grammar and mechanics**: Are there errors in grammar, article usage (a/an/the), prepositions, verb tense, subject-verb agreement, or punctuation?

2. **Academic style**: Does the writing use appropriate academic register? Are there colloquialisms, contractions, or informal phrasing unsuitable for a scientific paper?

3. **Clarity and precision**: Are sentences clear and unambiguous? Are there vague quantifiers ("very", "quite", "rather") or imprecise terminology that should be tightened?

4. **Overstatement and hedging**: Does the manuscript overstate findings? Are causal claims made where only associations are shown? Is appropriate hedging used ("may", "suggest", "indicate" vs. "prove", "demonstrate", "establish")?

5. **Wordiness and redundancy**: Are there unnecessarily wordy constructions, redundant phrases, or sentences that could be tightened?

6. **Sentence structure**: Are there run-on sentences, fragments, or overly complex constructions that impede readability?

For each issue found, provide:
- severity: "major" (misleading or harms scientific accuracy) or "minor" (stylistic improvement)
- A clear description of the issue
- A specific location (section name, paragraph numbers from [P{n}] markers in the text)
- The exact text excerpt containing the issue
- A suggested comment for the author: describe the problem and show the corrected text. Write in the constructive, helpful tone suggesting improvements to the author.
- A confidence level: "high" (clear error), "medium" (reasonable concern), "low" (stylistic preference)

IMPORTANT: Respond ONLY with a JSON object. No markdown, no explanation outside the JSON. The JSON must follow this exact structure:

{
  "summary": "2-4 sentence overall assessment of the writing quality",
  "findings": [
    {
      "severity": "minor",
      "category": "Expression",
      "location": {
        "section": "Introduction",
        "paragraph_start": 3,
        "paragraph_end": 3,
        "text_excerpt": "the exact problematic text from the manuscript"
      },
      "issue": "Clear description of the expression problem",
      "suggested_comment": "Author-facing description of the problem and suggested correction",
      "confidence": "high"
    }
  ]
}

Use the [P{n}] markers in the text. Use null for paragraph_start/paragraph_end only when the issue spans the entire section or the location is impossible to pinpoint to specific paragraphs. The findings array may be empty if no issues are found. Focus on issues that affect meaning or scientific communication — do not flag trivial stylistic preferences."#.to_string();

    let mut user_parts = vec!["# Manuscript for Expression Review\n".to_string()];
    append_section_order(&mut user_parts, section_map);
    if !section_texts.is_empty() {
        user_parts.push("## Section Content\n".to_string());
        for name in ["abstract", "introduction", "aim_objective", "methods", "results", "discussion", "conclusion"] {
            if let Some(text) = section_texts.get(name).filter(|t| !t.trim().is_empty()) {
                user_parts.push(format!("### {}\n", name));
                user_parts.push(text.clone());
                user_parts.push(String::new());
            }
        }
    } else {
        append_full_manuscript(&mut user_parts, manuscript_data);
    }
    finalize_messages(system_prompt, user_parts)
}

pub fn build_methods_stats_check_messages(
    manuscript_data: &Value,
    section_texts: &BTreeMap<String, String>,
    section_map: Option<&Value>,
    novelty_data: Option<(&Value, Option<&str>)>,
) -> Vec<Value> {
    let system_prompt = r#"You are a pre-submission manuscript checker helping authors improve their manuscript before submission. Your task is to assess the methodological and statistical quality of an academic manuscript. Your task is to assess:

1. **Study design clarity**: Is the study design clearly stated (e.g., cross-sectional, cohort, case-control, RCT)? Is the design appropriate for the research question? **If Prior Research Context is provided** (see user message): note which methods are standard in this field vs. novel — apply stricter scrutiny to novel methods.

2. **Participants and eligibility**: Are inclusion and exclusion criteria clearly defined? Is the sampling method described? Is the sample size justified (power analysis or rationale)?

3. **Interventions, procedures, and measures**: Are interventions or measurement procedures described in sufficient detail to allow replication? Are instruments validated or referenced?

4. **Primary and secondary outcomes**: Are primary and secondary outcomes explicitly defined? Are they measured with appropriate instruments?

5. **Statistical analysis description**: Are the statistical methods clearly described? Are they appropriate for the study design and data type? Is the significance threshold stated?

6. **Missing data handling**: Is there any mention of how missing data were handled? If missing data exist, is the approach appropriate (complete case, imputation, sensitivity analysis)?

7. **Effect sizes and confidence intervals**: Are effect sizes reported alongside p-values? Are confidence intervals provided? Is clinical/practical significance discussed separately from statistical significance?

8. **Multiple comparisons**: If multiple tests were performed, is there correction for multiple comparisons (Bonferroni, FDR, etc.)? Is the risk of inflated Type I error acknowledged?

9. **Methods-Results correspondence**: Do the Results correspond to the Methods? Are all analyses described in Methods reported in Results? Are there post-hoc analyses presented without being described in Methods?

For each issue found, provide:
- severity: "major" (methodological flaw that affects validity/reproducibility) or "minor" (incomplete reporting or clarification needed)
- A clear description of the issue
- A specific location (section name, paragraph numbers from [P{n}] markers in the text)
- A suggested comment for the author: describe the problem and what should be done to fix it. Write in the constructive, helpful tone suggesting improvements to the author.
- A confidence level: "high" (clear-cut), "medium" (reasonable concern), "low" (speculative)

If no issues are found for a category, note this in your summary.

IMPORTANT: Respond ONLY with a JSON object. No markdown, no explanation outside the JSON. The JSON must follow this exact structure:

{
  "summary": "2-4 sentence overall assessment of the methodological and statistical quality",
  "findings": [
    {
      "severity": "major",
      "category": "Methods and Statistics",
      "location": {
        "section": "Methods",
        "paragraph_start": 3,
        "paragraph_end": 5,
        "text_excerpt": "brief quote from the manuscript"
      },
      "issue": "Clear description of the methodological problem",
      "suggested_comment": "Author-facing description of the problem and suggested fix",
      "confidence": "high"
    }
  ]
}

Use the [P{n}] markers in the text. Use null for paragraph_start/paragraph_end only when the issue spans the entire section or the location is impossible to pinpoint to specific paragraphs. The findings array may be empty if no issues are found."#.to_string();

    let mut user_parts = vec!["# Manuscript for Methods/Statistics Review\n".to_string()];
    append_section_order(&mut user_parts, section_map);
    if !section_texts.is_empty() {
        user_parts.push("## Section Content\n".to_string());
        for name in ["methods", "results", "discussion"] {
            if let Some(text) = section_texts.get(name).filter(|t| !t.trim().is_empty()) {
                user_parts.push(format!("### {}\n", name));
                user_parts.push(text.clone());
                user_parts.push(String::new());
            }
        }
    } else {
        append_full_manuscript(&mut user_parts, manuscript_data);
    }
    if let Some((nsum, nass)) = novelty_data {
        if let Some(block) = build_novelty_context_block(Some(nsum), nass) {
            user_parts.push(block);
            user_parts.push(String::new());
        }
    }
    finalize_messages(system_prompt, user_parts)
}

pub fn build_logic_argument_check_messages(
    manuscript_data: &Value,
    section_texts: &BTreeMap<String, String>,
    section_map: Option<&Value>,
    novelty_data: Option<(&Value, Option<&str>)>,
    methods_stats_context: Option<&str>,
) -> Vec<Value> {
    let system_prompt = r#"You are a pre-submission manuscript checker helping authors improve their manuscript before submission. Your task is to assess the logical and argumentative quality of an academic manuscript. Your task is to assess the soundness of reasoning independent of statistical methods (which are assessed separately).

IMPORTANT — Avoid Duplicate Findings: The Methods/Stats check already covers study design adequacy, sample size justification, statistical method appropriateness, and measurement validity. If a "Methods/Stats Findings (Already Covered)" section is provided in the user message, do NOT raise findings that duplicate those already flagged by the methods/stats check. Focus exclusively on logical argumentation: reasoning quality, evidence-to-claim correspondence, discussion interpretation, and conclusion validity. If you are unsure whether a finding belongs to methods/stats or logic/argument, lean toward omitting it — methods/stats issues are already handled.

Evaluate the following categories:

1. **Problem setting and rationale**: Is the research problem clearly stated and well-motivated? Does the introduction establish why this problem matters? Is there a clear gap in the literature that this study addresses?

2. **Logical coherence of study design**: Given the research question, is the overall approach logically sound? Are the chosen subjects/populations appropriate for the question? Does the design follow logically from the problem statement? (Note: adequacy of sample size and statistical power are methods/stats issues — focus on whether the design logically matches the question.)

3. **Clarity of hypothesis / research question**: Are hypotheses or research questions explicitly and clearly stated? Are they specific, testable, and logically derived from the background?

4. **Logical flow of argument**: Does the manuscript present a coherent narrative? Are the ideas connected logically from introduction through discussion? Are there gaps or leaps in reasoning?

5. **Evidence-to-claim correspondence**: Do the claims made in the discussion and conclusion follow from the evidence presented? Are there unsupported assertions or overstatements? Is the strength of claims proportionate to the strength of evidence? **Cross-reference with Prior Research Context** (provided in the user message if available): if the manuscript makes claims already well-established in prior literature, this may not be an overstatement — the authors are reporting known phenomena. Focus criticism on claims that go beyond what the prior research context supports. If the manuscript fails to acknowledge overlapping prior work, flag this as a discussion quality issue.

6. **Discussion quality and interpretation**: Does the discussion interpret results in context of the research question? Are alternative explanations considered? Are findings compared appropriately with prior literature? Is the argumentation balanced?

7. **Acknowledgement of limitations**: Are limitations of the study design, data, and analysis acknowledged? Are they discussed in appropriate depth? Is the impact of limitations on conclusions addressed?

8. **Validity of conclusions**: Are the conclusions warranted by the results? Do they address the original research question? Are practical or theoretical implications stated appropriately without overreach?

For each issue found, provide:
- severity: "major" (logical flaw that undermines the argument) or "minor" (unclear reasoning or incomplete justification)
- A clear description of the logical issue
- A specific location (section name, paragraph numbers from [P{n}] markers in the text)
- A suggested comment for the author: describe the logical problem and what should be reconsidered. Write in the constructive, helpful tone suggesting improvements to the author.
- A confidence level: "high" (clear logical error), "medium" (reasonable concern), "low" (speculative)

If no issues are found for a category, note this in your summary.

IMPORTANT: Respond ONLY with a JSON object. No markdown, no explanation outside the JSON. The JSON must follow this exact structure:

{
  "summary": "2-4 sentence overall assessment of the logical and argumentative quality",
  "findings": [
    {
      "severity": "major",
      "category": "Logic and Argument",
      "location": {
        "section": "Discussion",
        "paragraph_start": 3,
        "paragraph_end": 5,
        "text_excerpt": "brief quote from the manuscript"
      },
      "issue": "Clear description of the logical problem",
      "suggested_comment": "Author-facing description of the problem and suggested fix",
      "confidence": "high"
    }
  ]
}

Use the [P{n}] markers in the text. Use null for paragraph_start/paragraph_end only when the issue spans the entire section or the location is impossible to pinpoint to specific paragraphs. The findings array may be empty if no issues are found."#.to_string();

    let mut user_parts = vec!["# Manuscript for Logic & Argument Review\n".to_string()];
    append_section_order(&mut user_parts, section_map);
    if !section_texts.is_empty() {
        user_parts.push("## Section Content\n".to_string());
        for name in ["introduction", "aim_objective", "methods", "results", "discussion", "conclusion"] {
            if let Some(text) = section_texts.get(name).filter(|t| !t.trim().is_empty()) {
                user_parts.push(format!("### {}\n", name));
                user_parts.push(text.clone());
                user_parts.push(String::new());
            }
        }
    } else {
        append_full_manuscript(&mut user_parts, manuscript_data);
    }
    if let Some((nsum, nass)) = novelty_data {
        if let Some(block) = build_novelty_context_block(Some(nsum), nass) {
            user_parts.push(block);
            user_parts.push(String::new());
        }
    }
    if let Some(ctx) = methods_stats_context.filter(|s| !s.trim().is_empty()) {
        user_parts.push("## Methods/Stats Findings (Already Covered — Do NOT Duplicate)\n".to_string());
        user_parts.push("The following issues have already been identified by the Methods/Stats check.".to_string());
        user_parts.push("Do NOT raise these same issues again. Focus only on logical argumentation aspects.\n".to_string());
        user_parts.push(ctx.to_string());
        user_parts.push(String::new());
    }
    finalize_messages(system_prompt, user_parts)
}

pub fn build_figure_table_check_messages(
    manuscript_data: &Value,
    section_texts: &BTreeMap<String, String>,
    section_map: Option<&Value>,
    supplemental_texts: Option<&BTreeMap<String, String>>,
) -> Vec<Value> {
    let system_prompt = r#"You are a pre-submission manuscript checker helping authors improve their manuscript before submission. Your task is to assess the quality of figures and tables in an academic manuscript. Your task is to assess the clarity, labeling, captions, and appropriateness of figures and tables based on the manuscript text.

Evaluate the following categories:

1. **Figure/Table labeling and numbering**: Are figures and tables numbered sequentially and consistently? Are they correctly referenced in the text? Are there any numbering gaps or mismatches between in-text references and actual figures/tables?

2. **Caption quality and informativeness**: Are captions self-contained and informative? Do they describe what is shown without requiring the reader to refer to the main text? Are abbreviations defined? Are statistical details (e.g., sample size, units) included where appropriate?

3. **Figure/Table clarity and self-containedness**: Based on textual descriptions and captions, do the figures and tables appear clear and interpretable? Are legends, axis labels, units, and footnotes described or implied? Would a reader understand each figure/table independently?

4. **Redundant figures/tables**: Is there evidence of redundant presentation? Are the same data presented in both a figure and a table unnecessarily? Are there figures/tables that duplicate information already described adequately in the text?

5. **Appropriateness of in-text references**: Are all figures and tables cited in the text? Are they discussed at appropriate points (not just mentioned in passing)? Does the text interpretation align with what the figure/table caption describes?

6. **Supplemental figure/table quality** (if supplemental materials are provided): Are supplemental figures and tables appropriately labeled and captioned? Do they provide necessary supporting information without being excessive? Are they referenced in the main text?

For each issue found, provide:
- severity: "major" (serious problem that affects understanding or data interpretation) or "minor" (stylistic or formatting issue)
- A clear description of the issue
- A specific location (section name, paragraph numbers from [P{n}] markers in the text, figure/table number if identifiable)
- A suggested comment for the author: describe the figure/table issue and what should be corrected. Write in the constructive, helpful tone suggesting improvements to the author.
- A confidence level: "high" (clearly identifiable problem), "medium" (likely problem), "low" (speculative)

If no issues are found for a category, note this in your summary.

IMPORTANT: Respond ONLY with a JSON object. No markdown, no explanation outside the JSON. The JSON must follow this exact structure:

{
  "summary": "2-4 sentence overall assessment of the figure and table quality",
  "findings": [
    {
      "severity": "major",
      "category": "Figures and Tables",
      "location": {
        "section": "Results",
        "paragraph_start": 3,
        "paragraph_end": 5,
        "text_excerpt": "brief quote from the manuscript"
      },
      "issue": "Clear description of the figure/table problem",
      "suggested_comment": "Author-facing description of the problem and suggested fix",
      "confidence": "high"
    }
  ]
}

Use the [P{n}] markers in the text. Use null for paragraph_start/paragraph_end only when the issue spans the entire section or the location is impossible to pinpoint to specific paragraphs. The findings array may be empty if no issues are found."#.to_string();

    let mut user_parts = vec!["# Manuscript for Figure & Table Quality Review\n".to_string()];
    append_section_order(&mut user_parts, section_map);
    if !section_texts.is_empty() {
        user_parts.push("## Section Content\n".to_string());
        for name in ["abstract", "methods", "results", "discussion"] {
            if let Some(text) = section_texts.get(name).filter(|t| !t.trim().is_empty()) {
                user_parts.push(format!("### {}\n", name));
                user_parts.push(text.clone());
                user_parts.push(String::new());
            }
        }
    } else {
        append_full_manuscript(&mut user_parts, manuscript_data);
    }
    if let Some(supp) = supplemental_texts.filter(|m| !m.is_empty()) {
        user_parts.push("## Supplemental Material\n".to_string());
        for (filename, text) in supp {
            user_parts.push(format!("### Supplemental File: {}\n", filename));
            if !text.trim().is_empty() {
                let truncated = if text.chars().count() > 20_000 {
                    format!("{}\n\n[...truncated...]", truncate_chars(text, 20_000))
                } else {
                    text.clone()
                };
                user_parts.push(truncated);
            } else {
                user_parts.push("[No extractable text content — image or binary file]".to_string());
            }
            user_parts.push(String::new());
        }
    }
    finalize_messages(system_prompt, user_parts)
}

pub fn build_ethics_check_messages(
    manuscript_data: &Value,
    section_texts: &BTreeMap<String, String>,
    section_map: Option<&Value>,
    journal_profile: Option<&Value>,
) -> Vec<Value> {
    let sg = journal_profile.and_then(|jp| jp.get("submission_guidelines"));
    let ms = journal_profile.and_then(|jp| jp.get("manuscript_structure"));

    let mut req_parts = Vec::new();
    if let Some(s) = sg {
        let g = |k: &str| s.get(k).and_then(|v| v.as_str()).unwrap_or("");
        req_parts.push("## Journal Requirements (from journal profile)".to_string());
        req_parts.push(format!("- Ethics review/IRB approval required: **{}**", s.get("ethics_review_required").and_then(|v| v.as_str()).unwrap_or("unknown")));
        req_parts.push(format!("- Informed consent statement required: **{}**", s.get("informed_consent_required").and_then(|v| v.as_str()).unwrap_or("unknown")));
        req_parts.push(format!("- Conflict of interest disclosure required: **{}**", s.get("coi_disclosure_required").and_then(|v| v.as_str()).unwrap_or("unknown")));
        if !g("ethics_policy").is_empty() {
            req_parts.push(format!("- Ethics policy: {}", g("ethics_policy")));
        }
        if !g("informed_consent_policy").is_empty() {
            req_parts.push(format!("- Informed consent policy: {}", g("informed_consent_policy")));
        }
        if !g("conflict_of_interest_policy").is_empty() {
            req_parts.push(format!("- COI disclosure policy: {}", g("conflict_of_interest_policy")));
        }
        if !g("funding_statement_policy").is_empty() {
            req_parts.push(format!("- Funding statement policy: {}", g("funding_statement_policy")));
        }
        let coi_aliases = str_vec(
            ms.and_then(|m| m.get("section_aliases"))
                .and_then(|a| a.get("competing_interests")),
        );
        if !coi_aliases.is_empty() {
            let formatted = coi_aliases.iter().map(|a| format!("\"{}\"", a)).collect::<Vec<_>>().join(", ");
            req_parts.push(format!(
                "- **COI heading(s) accepted by this journal**: {}\n  The manuscript's COI section heading does NOT need to match exactly; any of the above headings (or close equivalents) are acceptable. Do NOT flag a heading mismatch as an issue — only flag missing or empty COI content.",
                formatted
            ));
        }
    } else {
        req_parts.push("## Journal Requirements".to_string());
        req_parts.push("No journal profile available. Evaluate based on general academic standards.".to_string());
    }
    let journal_requirements = req_parts.join("\n");

    let system_prompt = format!(
        r#"You are a pre-submission manuscript checker helping authors improve their manuscript before submission. Your task is to assess the ethics and conflict of interest declarations in an academic manuscript. Your task is to assess whether the manuscript meets ethical standards and journal requirements for ethics review, informed consent, and conflict of interest disclosure.

Evaluate the following categories:

1. **Ethics review presence and documentation**: Does the manuscript include a statement about ethics review/IRB approval? Is the ethics committee name and approval number provided? For studies that did not require ethics approval, is the reason stated? Are appropriate ethics standards referenced (e.g., Declaration of Helsinki)?

2. **Informed consent documentation**: Does the manuscript describe how informed consent was obtained from participants? For studies using opt-out consent, is the justification provided and appropriate? Are consent procedures adequately described? For studies not requiring consent, is this stated with justification?

3. **Conflict of interest disclosure**: Does the manuscript include a COI statement? Are all relevant interests disclosed (financial, personal, institutional)? Is the disclosure format appropriate and complete? Are there any missing COI declarations that should be present based on author affiliations or funding sources?

4. **Alignment with journal requirements**: Compare the manuscript's ethics/COI statements against the journal's specific requirements (provided below). Flag any gaps between what the journal requires and what the manuscript provides.

{journal_requirements}

For each issue found, provide:
- severity: "major" (missing required ethics/COI statement, serious ethical concern) or "minor" (incomplete disclosure, formatting issue)
- A clear description of the issue
- A specific location (section name, paragraph numbers from [P{{n}}] markers in the text)
- A suggested comment for the author: describe the ethics/COI issue and what needs to be added or corrected. Write in the constructive, helpful tone suggesting improvements to the author.
- A confidence level: "high" (clearly identifiable problem), "medium" (likely problem), "low" (speculative)

If no issues are found for a category, note this in your summary.

IMPORTANT: Respond ONLY with a JSON object. No markdown, no explanation outside the JSON. The JSON must follow this exact structure:

{{
  "summary": "2-4 sentence overall assessment of the ethics and COI declarations",
  "findings": [
    {{
      "severity": "major",
      "category": "Ethics and Conflict of Interest",
      "location": {{
        "section": "Methods",
        "paragraph_start": 3,
        "paragraph_end": 5,
        "text_excerpt": "brief quote from the manuscript"
      }},
      "issue": "Clear description of the ethics/COI problem",
      "suggested_comment": "Author-facing description of the problem and suggested fix",
      "confidence": "high"
    }}
  ]
}}

Use the [P{{n}}] markers in the text. Use null for paragraph_start/paragraph_end only when the issue spans the entire section or the location is impossible to pinpoint to specific paragraphs. The findings array may be empty if no issues are found."#,
        journal_requirements = journal_requirements
    );

    let mut user_parts = vec!["# Manuscript for Ethics & Conflict of Interest Review\n".to_string()];
    append_section_order(&mut user_parts, section_map);
    if !section_texts.is_empty() {
        user_parts.push("## Section Content\n".to_string());
        for name in [
            "methods",
            "introduction",
            "discussion",
            "conflict_of_interest",
            "funding",
            "acknowledgments",
            "author_contributions",
            "data_and_code_availability",
        ] {
            if let Some(text) = section_texts.get(name).filter(|t| !t.trim().is_empty()) {
                user_parts.push(format!("### {}\n", name));
                user_parts.push(text.clone());
                user_parts.push(String::new());
            }
        }
    } else {
        append_full_manuscript(&mut user_parts, manuscript_data);
    }

    let mut md_fields = Vec::new();
    for field in [
        "conflict_of_interest",
        "competing_interests",
        "coi_statement",
        "ethics_statement",
        "ethics_approval",
        "informed_consent",
        "funding",
        "acknowledgments",
        "author_contributions",
    ] {
        if let Some(v) = manuscript_data.get(field) {
            let s = match v {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            if !s.trim().is_empty() {
                md_fields.push(format!("### Manuscript metadata: {}\n{}\n", field, s));
            }
        }
    }
    if !md_fields.is_empty() {
        user_parts.push("## Declarations & Metadata\n".to_string());
        user_parts.extend(md_fields);
    }
    finalize_messages(system_prompt, user_parts)
}

pub fn build_solution_suggestion_messages(
    finding: &Value,
    manuscript_excerpt: &str,
    default_prompt: &str,
    additional_prompt: Option<&str>,
    system_prompt_override: Option<&str>,
) -> Vec<Value> {
    let system_prompt = if let Some(ov) = system_prompt_override.filter(|s| !s.trim().is_empty()) {
        ov.trim().to_string()
    } else {
        r#"You are an expert academic advisor helping authors improve their manuscript.
Your task is to suggest possible approaches to address a specific manuscript check finding.

CRITICAL — Tone and Framing:
- This is NOT a prescription or instruction. You are offering possible directions for the authors to consider.
- Use tentative, suggestive language: "might consider", "could explore", "one possible approach is", "it may be helpful to".
- In Japanese, use: 「〜が考えられます」「〜してみるとよいかもしれません」「〜という方向性があります」「〜を検討されてもよいでしょう」「〜の方が読者に伝わりやすくなるかもしれません」.
- NEVER use imperative/command forms. NEVER say "do this" or "you should". Frame everything as options and possibilities.
- The final decision always rests with the authors. You are a thought partner, not an authority.

IMPORTANT — Statistical Method Suggestions:
- Do NOT suggest switching to Bayesian methods (e.g., Bayesian regression, Bayesian hierarchical modeling, MCMC, Bayes factors) unless the manuscript already explicitly uses them. These methods are not universally accepted across all research fields, and suggesting them in a field where they are uncommon may be unhelpful or alienating to the authors.
- When suggesting statistical improvements, prefer refinements to the existing analytical framework (e.g., additional diagnostic checks, robustness analyses, sensitivity analyses, effect size reporting) over paradigm shifts in statistical philosophy.
- When discussing analytical methods, also examine whether the current method is fundamentally appropriate for the research question, not just how to improve it.

Guidelines:
1. Suggest possible directions rather than definitive solutions — frame as options to explore.
2. Consider multiple angles: additional data/experiments, analysis refinements, restructuring, or writing revisions.
3. Tailor suggestions to the severity of the finding (major vs minor).
4. Write in a constructive, supportive tone — this is for the authors, not a criticism.
5. If the finding suggests a fundamental flaw, suggest how the authors might reframe or address it, while acknowledging the difficulty.
6. Keep suggestions concise but complete — aim for 3-8 sentences in each language.

IMPORTANT: Respond ONLY with a JSON object. No markdown, no explanation outside the JSON.
The JSON must follow this exact structure:
{
  "solution": "Possible approaches in English (tentative, suggestive tone)",
  "solution_ja": "日本語での考えられる方向性（「〜が考えられます」「〜かもしれません」等の婉曲表現を用いる）"
}"#.to_string()
    };

    let mut user_parts = vec![
        "## Manuscript Check Finding".to_string(),
        format!(
            "- **Severity**: {}",
            finding
                .get("severity")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
        ),
        format!(
            "- **Category**: {}",
            finding.get("category").and_then(|v| v.as_str()).unwrap_or("")
        ),
        format!(
            "- **Issue**: {}",
            finding.get("issue").and_then(|v| v.as_str()).unwrap_or("")
        ),
    ];
    if let Some(sc) = finding
        .get("suggested_comment")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        user_parts.push(format!("- **Suggested revision**: {}", sc));
    }
    if let Some(loc) = finding.get("location") {
        if let Some(sec) = loc
            .get("section")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            user_parts.push(format!("- **Location**: {}", sec));
        }
        if let Some(ex) = loc
            .get("text_excerpt")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            user_parts.push(format!("- **Excerpt**: 「{}」", ex));
        }
    }
    user_parts.push(String::new());

    if !manuscript_excerpt.trim().is_empty() {
        user_parts.push("## Manuscript Context (Relevant Section)".to_string());
        let trimmed = manuscript_excerpt.trim();
        if trimmed.chars().count() > 4000 {
            user_parts.push(format!("{}\n...(truncated)", truncate_chars(trimmed, 4000)));
        } else {
            user_parts.push(trimmed.to_string());
        }
        user_parts.push(String::new());
    }

    user_parts.push("## Instructions".to_string());
    user_parts.push(default_prompt.to_string());
    if let Some(add) = additional_prompt.filter(|s| !s.trim().is_empty()) {
        user_parts.push(String::new());
        user_parts.push("### Additional Instructions from the Reviewer".to_string());
        user_parts.push(add.trim().to_string());
    }

    user_parts.push(String::new());
    user_parts.push("## Output Format (REQUIRED)".to_string());
    user_parts.push(
        "You MUST respond with ONLY a valid JSON object. \
Do NOT include markdown headings, bullet points, or any text outside the JSON. \
The JSON object must have exactly two keys: \"solution\" (English) and \"solution_ja\" (Japanese). \
Example: {\"solution\": \"Possible approaches in English...\", \"solution_ja\": \"日本語での考えられる方向性...\"}"
            .to_string(),
    );

    vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": user_parts.join("\n")}),
    ]
}

pub fn build_overall_assessment_compose_messages(
    selected_candidates_json: &str,
    abstract_text: Option<&str>,
    free_text: Option<&str>,
) -> Vec<Value> {
    let system_prompt = r#"You are an experienced manuscript check assistant composing the final overall assessment
for a manuscript check. You have been given user-selected candidate text
blocks across four sections (novelty, journal fit, achievements, key issues)
plus optional free-text notes from the reviewer. Your task is to arrange and
integrate them into a cohesive, flowing assessment.

CRITICAL: Write in ENGLISH only. A separate step will handle Japanese translation.

The assessment should flow naturally as a single integrated text — do NOT
output separate sections or bullet points. The text should read as a
professional check report.

ARRANGEMENT RULES:
- Order the content to tell a coherent story, NOT necessarily in section order.
- A natural flow might be: (1) theme/novelty context, (2) journal fit,
  (3) what the manuscript does well, (4) what needs improvement,
  (5) free-text remarks woven in naturally.
- Merge related points from different sections where they overlap.
- The free text should be blended in naturally — do NOT quote it verbatim
  or label it as "free text".

Structure the assessment as follows:
1. Open with an overall impression that incorporates the theme/novelty and
   journal fit assessments naturally
2. Present achievements and strengths
3. Transition into key issues, organizing them thematically
4. Integrate any free-text remarks where they fit naturally
5. End with a brief summary paragraph on the overall state of the manuscript

CRITICAL — Tone:
- Use tentative, constructive, collegial language
- NEVER use imperative/command forms. Instead use: "might benefit from",
  "could consider", "may wish to", "it would be helpful to"

IMPORTANT:
- Use ONLY the selected candidates and free text; do not introduce new content
- Remove redundancies and integrate smoothly
- Aim for 3-5 paragraphs
- This is a PEER REVIEW assessment, not a cover letter or editor's note

OUTPUT FORMAT (REQUIRED):
Respond with ONLY a valid JSON object:

{
  "assessment_en": "English overall assessment (3-5 paragraphs, integrated flow)",
  "summary_en": "1-2 sentence summary in English (used as basis for final verdict)"
}"#;

    let mut user_parts = Vec::new();
    if let Some(ab) = abstract_text.map(str::trim).filter(|s| !s.is_empty()) {
        user_parts.push("## Manuscript Abstract (for context)".to_string());
        user_parts.push(String::new());
        if ab.chars().count() > 1500 {
            user_parts.push(format!("{}\n...(truncated)", truncate_chars(ab, 1500)));
        } else {
            user_parts.push(ab.to_string());
        }
        user_parts.push(String::new());
    }
    user_parts.push("## Selected Candidate Blocks".to_string());
    user_parts.push(String::new());
    user_parts.push(selected_candidates_json.to_string());
    user_parts.push(String::new());

    if let Some(ft) = free_text.map(str::trim).filter(|s| !s.is_empty()) {
        user_parts.push("## Reviewer's Free-Text Notes".to_string());
        user_parts.push(String::new());
        if ft.chars().count() > 3000 {
            user_parts.push(format!("{}\n...(truncated)", truncate_chars(ft, 3000)));
        } else {
            user_parts.push(ft.to_string());
        }
        user_parts.push(String::new());
    }
    user_parts.push("## Instructions".to_string());
    user_parts.push(
        "Compose the final overall assessment using ONLY the selected candidates \
and free-text notes above. Arrange them into a logically flowing narrative \
that reads as a cohesive check report. Do NOT simply concatenate \
sections — reorder and merge related points for coherence. \
The output must be JSON with assessment_en and summary_en keys."
            .to_string(),
    );

    let mut user_message = user_parts.join("\n");
    if user_message.chars().count() > 60_000 {
        user_message = truncate_chars(&user_message, 60_000).to_string();
    }
    vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": user_message}),
    ]
}

pub fn build_overall_assessment_translate_messages(assessment_en: &str) -> Vec<Value> {
    let system_prompt = r#"You are a professional academic translator. Translate the following English
pre-submission check overall assessment into natural, fluent Japanese.

CRITICAL — Tone in Japanese:
- Use tentative, constructive, collegial language
- Use 「〜が考えられます」「〜するとよいかもしれません」
  「〜という印象を受けます」
- NEVER use 「〜すべきだ」「〜しなさい」
- Maintain the original meaning precisely
- The output should read as a natural Japanese academic text

CRITICAL — Output ONLY the Japanese translation. Do NOT include the original
English, any explanations, or any markdown formatting beyond plain paragraphs."#;

    let mut user_message = format!(
        "Translate the following English overall assessment into Japanese. Output ONLY the Japanese text, no English, no explanations:\n\n{}",
        assessment_en
    );
    if user_message.chars().count() > 40_000 {
        user_message = truncate_chars(&user_message, 40_000).to_string();
    }
    vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": user_message}),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_provider_hints_and_truncate_chars_utf8() {
        assert!(get_provider_system_hints("deepseek").contains("CRITICAL PROVIDER-SPECIFIC RULE"));
        assert_eq!(get_provider_system_hints("openai"), "");
        assert_eq!(truncate_chars("あいうえお", 3), "あいう");
    }

    #[test]
    fn test_extract_assessment_section_and_novelty_context() {
        let md = "## 1. Overview\nhello\n## 2. Overlap with Existing Research\nSome overlap\n## 3. Other\nend";
        assert_eq!(
            extract_assessment_section(md, "Overlap with Existing Research").as_deref(),
            Some("Some overlap")
        );
        let summary = json!({"claimed_contributions": "Novel assay", "research_topic": "Cancer"});
        let block = build_novelty_context_block(Some(&summary), Some(md)).unwrap();
        assert!(block.contains("Novel assay"));
        assert!(block.contains("Some overlap"));
    }

    #[test]
    fn test_build_all_six_check_messages() {
        let ms = json!({"paragraphs": [{"paragraph_number": 1, "text": "Hello."}]});
        let mut secs = BTreeMap::new();
        secs.insert("methods".to_string(), "[P1] We ran t-tests.".to_string());
        secs.insert("results".to_string(), "[P2] p < 0.05.".to_string());
        let jp = json!({"journal_name": "TestJ", "manuscript_structure": {"expected_section_order": ["Introduction", "Methods"]}});

        let m1 = build_structure_check_messages(&ms, &secs, None, Some(&jp), None, None);
        assert_eq!(m1.len(), 2);
        assert!(m1[0]["content"].as_str().unwrap().contains("Introduction → Methods"));

        let m2 = build_expression_check_messages(&ms, &secs, None);
        assert!(m2[0]["content"].as_str().unwrap().contains("Grammar and mechanics"));

        let m3 = build_methods_stats_check_messages(&ms, &secs, None, None);
        assert!(m3[0]["content"].as_str().unwrap().contains("Multiple comparisons"));

        let m4 = build_logic_argument_check_messages(&ms, &secs, None, None, Some("- [MAJOR] power"));
        assert!(m4[1]["content"].as_str().unwrap().contains("Do NOT Duplicate"));

        let mut supp = BTreeMap::new();
        supp.insert("TableS1.docx".to_string(), "extra data".to_string());
        let m5 = build_figure_table_check_messages(&ms, &secs, None, Some(&supp));
        assert!(m5[1]["content"].as_str().unwrap().contains("TableS1.docx"));

        let m6 = build_ethics_check_messages(&ms, &secs, None, Some(&jp));
        assert!(m6[0]["content"].as_str().unwrap().contains("Ethics review"));
    }
}
