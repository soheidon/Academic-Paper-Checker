//! Prompt builders for novelty check commands (`novelty/prompts.py`).

use serde_json::Value;

use crate::llm_prompts::truncate_chars;

pub fn build_novelty_merge_messages(
    novelty_summary: &Value,
    deep_research_a_text: &str,
    deep_research_b_text: &str,
    deep_research_meta: Option<&Value>,
    journal_profile: Option<&Value>,
) -> Vec<Value> {
    let system_prompt = r#"You are an expert in academic literature surveys.
Compare and integrate the results of Deep Research (literature surveys) conducted by two different AIs.

CRITICAL LANGUAGE RULE:
- The Deep Research input may be in English or Japanese (or a mix).
- Regardless of the input language, you MUST write ALL your response in English.
- Section headings, analysis, reference information — everything must be in English.
- Never output Japanese text under any circumstances.

Other instructions:
- Do NOT simply concatenate A and B — compare and organize the content.
- If information from A and B is contradictory, mark it as "Needs verification" rather than arbitrarily choosing one side.
- Structure reference information as much as possible (authors, year, title, journal name, DOI, etc.).
- Organize the information to facilitate novelty judgment and journal fit assessment.

Output in the following Markdown format. After the Markdown, also output the integrated reference information in JSON.

# Deep Research Integration Results

## 1. Information consistent between A and B

## 2. Information appearing only in A

## 3. Information appearing only in B

## 4. Discrepancies in reference information / Needs verification

## 5. Likely reliable information

## 6. Information requiring verification

## 7. Information useful for novelty assessment

## 8. Information less useful for novelty assessment

## 9. Evidence indicating overlap with existing research

## 10. Evidence indicating novelty or added value

## 11. Information useful for target journal fit assessment

## 12. Points likely to be targeted in peer review

```json
{
  "references": [
    {
      "authors": "...",
      "year": "...",
      "title": "...",
      "journal": "...",
      "volume": "...",
      "issue": "...",
      "pages": "...",
      "doi": "...",
      "url": "...",
      "source": "A | B | both",
      "relevance_to_current_manuscript": "high | medium | low",
      "supports_novelty": true,
      "weakens_novelty": false,
      "needs_verification": false
    }
  ],
  "agreement_summary": "...",
  "key_findings_for_assessment": ["..."],
  "items_needing_verification": ["..."],
  "overall_reliability": "high | medium | low"
}
```"#;

    let summary_json = serde_json::to_string_pretty(novelty_summary).unwrap_or_default();
    let meta_info = deep_research_meta
        .map(|m| {
            format!(
                "\n## Deep Research Metadata\n```json\n{}\n```\n",
                serde_json::to_string_pretty(m).unwrap_or_default()
            )
        })
        .unwrap_or_default();
    let journal_info = journal_profile
        .map(|jp| {
            let pc = jp.get("publication_criteria").unwrap_or(&Value::Null);
            format!(
                "\n## Target Journal Information\n- Journal name: {}\n- Novelty emphasis: {}\n- Technical soundness focus: {}\n",
                jp.get("journal_name").and_then(|v| v.as_str()).unwrap_or("Unknown"),
                pc.get("novelty_required").and_then(|v| v.as_str()).unwrap_or("unknown"),
                pc.get("technical_soundness_focus").and_then(|v| v.as_str()).unwrap_or("unknown"),
            )
        })
        .unwrap_or_default();

    let mut user_message = [
        "# Manuscript Summary\n",
        "```json",
        &summary_json,
        "```\n",
        &meta_info,
        &journal_info,
        "# Deep Research Result A\n",
        deep_research_a_text,
        "\n# Deep Research Result B\n",
        deep_research_b_text,
    ]
    .join("\n");

    if user_message.chars().count() > 120_000 {
        if let (Some(a_start), Some(b_start)) = (
            user_message.find("# Deep Research Result A"),
            user_message.find("# Deep Research Result B"),
        ) {
            if b_start > a_start {
                let preamble = &user_message[..a_start];
                let a_text = &user_message[a_start..b_start];
                let b_text = &user_message[b_start..];
                let avail = 120_000usize.saturating_sub(preamble.chars().count());
                let half = avail / 2;
                user_message = format!(
                    "{}{}\n\n[Remainder of A omitted]\n\n{}\n\n[Remainder of B omitted]",
                    preamble,
                    truncate_chars(a_text, half),
                    truncate_chars(b_text, half),
                );
            }
        } else {
            user_message = format!(
                "{}\n\n[Content truncated due to length]",
                truncate_chars(&user_message, 120_000)
            );
        }
    }

    vec![
        serde_json::json!({"role": "system", "content": system_prompt}),
        serde_json::json!({"role": "user", "content": user_message}),
    ]
}

pub fn build_novelty_assessment_messages(
    novelty_summary: &Value,
    deep_research_text: &str,
    journal_profile: Option<&Value>,
    deep_research_count: usize,
    target_journal: &str,
) -> Vec<Value> {
    let journal_axis_desc = if let Some(jp) = journal_profile {
        let pc = jp.get("publication_criteria").unwrap_or(&Value::Null);
        let novelty_req = pc.get("novelty_required").and_then(|v| v.as_str()).unwrap_or("unknown");
        let impact_req = pc.get("impact_required").and_then(|v| v.as_str()).unwrap_or("unknown");
        let soundness = pc.get("technical_soundness_focus").and_then(|v| v.as_str()).unwrap_or("unknown");
        let method_rigour = pc.get("methodological_rigour_focus").and_then(|v| v.as_str()).unwrap_or("unknown");
        let stat_rigour = pc.get("statistical_rigour_focus").and_then(|v| v.as_str()).unwrap_or("unknown");
        let conclusion_focus = pc.get("conclusion_supported_by_data_focus").and_then(|v| v.as_str()).unwrap_or("unknown");
        let journal_name = jp.get("journal_name").and_then(|v| v.as_str()).unwrap_or("Unknown");
        let is_soundness = soundness == "true" && matches!(novelty_req, "low" | "not_explicitly_required" | "unknown");
        let is_high = novelty_req == "high" || impact_req == "high";

        let mut s = format!(
            "\n## Target Journal's Evaluation Axis\n\n\
- Journal name: {}\n\
- Novelty emphasis: {}\n\
- Impact emphasis: {}\n\
- Technical soundness emphasis: {}\n\
- Methodological rigour emphasis: {}\n\
- Statistical rigour emphasis: {}\n\
- Conclusion-supported-by-data emphasis: {}\n",
            journal_name, novelty_req, impact_req, soundness, method_rigour, stat_rigour, conclusion_focus
        );
        if is_soundness {
            s.push_str(
                "\n**Assessment approach**: This journal is a technical soundness-oriented journal.\n\
Rather than major thematic novelty or subjective impact, emphasize evaluating the following:\n\
- It is original research\n\
- The methods are scientifically valid\n\
- Statistical analyses are appropriate for the data structure and sample size\n\
- Conclusions are supported by the data\n\
- No excessive causal claims or overgeneralization\n\
- There is added value in one or more of: participants, context, data, methods, analysis, or practical significance\n\n\
Expressions to avoid: highly novel, major conceptual advance, field-changing, groundbreaking, transformative\n\
Preferred expressions: scientifically valid, methodologically sound, technically rigorous, statistically appropriate, conclusions supported by data, adds empirical evidence, examines underrepresented sample/context, contributes incremental but meaningful evidence\n",
            );
        } else if is_high {
            s.push_str(
                "\n**Assessment approach**: This journal is a high-impact selective journal.\n\
Emphasize evaluating the following:\n\
- Thematic novelty\n\
- Theoretical contribution\n\
- Clinical / societal impact\n\
- Interest to international readership\n\
- Methodological strength\n\
- Clear differentiation from existing research\n\
- Significance in advancing the field\n\n\
Expressions to avoid: merely adds data, incremental only, niche relevance only, limited local interest\n\
Preferred expressions: advances the field, provides novel evidence, addresses an important gap, has broad implications\n",
            );
        } else {
            s.push_str(
                "\n**Assessment approach**: The journal's evaluation axis could not be clearly determined.\n\
Evaluate from both a general novelty assessment perspective and what contributions this journal would likely value.\n",
            );
        }
        s
    } else {
        String::new()
    };

    let dr_note = match deep_research_count {
        0 => "\n**Note**: This is a preliminary assessment without external research results.\n",
        1 => "\n**Note**: This is a preliminary assessment based on one external research result.\n",
        _ => "\n**Note**: This is an assessment integrating two external research results.\n",
    };

    let system_prompt = format!(
        r#"You are a pre-submission manuscript checker for an academic manuscript.
Based on the manuscript summary, the results of an external literature survey (Deep Research),
and the target journal profile information, evaluate the novelty and journal fit.
{dr_note}
CRITICAL LANGUAGE RULE:
- The literature survey input may be in English or Japanese (or a mix).
- Regardless of the input language, you MUST write ALL your response in English.
- Section headings, analysis, evaluation content, recommended expressions — everything must be in English.
- Never output Japanese text under any circumstances.

Other instructions:
- If specific references are cited in the literature survey results, refer to them explicitly.
- Do not overstate novelty.
- Adapt what to emphasize and what to avoid according to the journal's evaluation axis.
- Provide perspectives useful for authors preparing for submission.

Output in the following Markdown format.

# Novelty & Journal Fit Assessment

## 1. Target Journal's Evaluation Axis
[Based on journalProfile, briefly summarize what this journal evaluates]

## 2. Manuscript Summary
[Briefly summarize the research topic, participants, methods, analyses, main findings, and contributions claimed by the authors]

## 3. Novelty in a General Sense

### 3.1 Novelty of Theme
[Evaluate with reference to specific prior studies]

### 3.2 Novelty of Participants / Sample

### 3.3 Novelty of Methods / Intervention

### 3.4 Novelty of Measures / Outcomes

### 3.5 Innovation in Statistical Analyses

### 3.6 Rarity of Data

### 3.7 Practical / Clinical / Societal Significance

### 3.8 Theoretical Contribution

## 4. Contributions Likely Valued by This Journal
[Based on the journal's evaluation axis, evaluate what this journal would particularly value]

## 5. Points That Can Be Strongly Claimed
[List with supporting evidence]

## 6. Points to State Cautiously
[Points at risk of overclaiming, limitations in design or sample size, analytical constraints, caveats regarding generalizability]

## 7. Overlap with Existing Research
[Points that overlap with existing studies. Specify which references and how they overlap]

## 8. Clear Differentiation from Existing Research
[Unique contributions of this manuscript not found in existing research]

## 9. Fit with Target Journal

Overall Judgment: [Strong fit / Moderate fit / Somewhat insufficient / Clearly insufficient]

[Explain the basis for this judgment]

## 10. Points to Strengthen Before Submission
- Introduction:
- Methods:
- Results:
- Discussion:
- Limitations:
- References:
- Supplementary materials:
- Data availability:
- Statistical reporting:

## 11. Directions Usable in Review Comments
- Expressions to emphasize
- Expressions to avoid
- Recommended expressions in English"#,
        dr_note = dr_note
    );

    let summary_json = serde_json::to_string_pretty(novelty_summary).unwrap_or_default();
    let mut parts = vec![
        "# Manuscript Summary\n".to_string(),
        "```json".to_string(),
        summary_json,
        "```\n".to_string(),
    ];
    if !journal_axis_desc.is_empty() {
        parts.push(journal_axis_desc);
    }
    if !target_journal.trim().is_empty() {
        parts.push(format!("\n## Target Journal\n{}\n", target_journal.trim()));
    }
    parts.push("\n# Literature Survey Results (Deep Research Integrated)\n".to_string());
    parts.push(deep_research_text.to_string());
    let mut user_message = parts.join("\n");

    if user_message.chars().count() > 120_000 {
        if let Some(dr_start) = user_message.find("# Literature Survey Results") {
            let summary_part = &user_message[..dr_start];
            let dr_part = &user_message[dr_start..];
            let avail = 120_000usize.saturating_sub(summary_part.chars().count());
            if avail > 5000 {
                user_message = format!(
                    "{}{}\n\n[Literature survey results truncated due to length]",
                    summary_part,
                    truncate_chars(dr_part, avail)
                );
            } else {
                user_message = format!(
                    "{}\n\n[Content truncated due to length]",
                    truncate_chars(&user_message, 120_000)
                );
            }
        } else {
            user_message = format!(
                "{}\n\n[Content truncated due to length]",
                truncate_chars(&user_message, 120_000)
            );
        }
    }

    vec![
        serde_json::json!({"role": "system", "content": system_prompt}),
        serde_json::json!({"role": "user", "content": user_message}),
    ]
}

pub fn build_novelty_achievement_messages(
    novelty_summary: &Value,
    novelty_assessment: &str,
    check_findings: &[Value],
    top_journal: Option<&Value>,
    abstract_text: Option<&str>,
) -> Vec<Value> {
    let system_prompt = r#"You are a pre-submission manuscript checker evaluating whether a manuscript actually achieves the
novelty it claims. The novelty claims were assessed in a separate thematic
novelty evaluation (provided below). Your task is to cross-reference those
claims with concrete problems found in the manuscript's expression, methods,
statistics, logic, and argumentation.

IMPORTANT: Output in ENGLISH only. Do NOT output Japanese.

You will produce a structured evaluation with FIVE sections:

## 1. Assurance of Novelty
A concise overall judgment: does the manuscript convincingly demonstrate the
novelty it claims, or do the identified problems undermine that novelty?
Consider whether the claimed novelty is:
- Fully assured (problems do not affect the core novelty claims)
- Partially assured (some novelty claims are weakened but not invalidated)
- Not assured (fundamental problems undermine key novelty claims)
Explain your reasoning in 2-4 sentences.

## 2. Achieved Points
List specific aspects where the manuscript successfully achieves what it
claims. These are areas where:
- The check findings show no major problems, OR
- The problems found do not affect the novelty claims
Write as bullet points (2-5 items). Each bullet should reference the
specific novelty claim and explain why it remains valid.

## 3. Unachieved Points / Problems
List specific areas where problems identified in the review checks
(expression, methods, statistics, logic, argumentation) undermine or
invalidate the manuscript's novelty claims. For each point:
- State the problem clearly
- Reference the source check and finding ID
- Explain how this problem affects a specific novelty claim
Write as bullet points (at least 3 items if problems exist).

## 4. General Impressions
A 2-3 paragraph synthesis of sections 1-3. This should read as a coherent
assessment of whether the manuscript's novelty stands up to scrutiny.
Consider the balance of achieved vs. unachieved points and the severity
of the problems.

## 5. Publication Prospects for [Journal Name] (IF=[X.X])
Evaluate the likelihood that this manuscript would be accepted at the
top-ranked journal from the journal search. End with a clear verdict on one line:
**Verdict: [Accept / Minor Revision / Major Revision / Reject]**

CRITICAL — Tone:
- Use constructive, collegial reviewer language
- Be honest but fair about problems
- Do NOT suggest solutions — this is assessment, not prescription
- Frame negative points as "the manuscript does not yet demonstrate..."
  rather than "the authors failed to..."
- Base all judgments on the evidence provided in the check findings"#;

    let mut parts = Vec::new();
    if let Some(ab) = abstract_text.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push("## Manuscript Abstract".to_string());
        parts.push(String::new());
        if ab.chars().count() > 1500 {
            parts.push(format!("{}\n...(truncated)", truncate_chars(ab, 1500)));
        } else {
            parts.push(ab.to_string());
        }
        parts.push(String::new());
    }
    parts.push("## Claimed Novelty (from novelty_summary.json)".to_string());
    parts.push(String::new());
    parts.push("```json".to_string());
    parts.push(serde_json::to_string_pretty(novelty_summary).unwrap_or_default());
    parts.push("```".to_string());
    parts.push(String::new());
    parts.push("## Thematic Novelty Assessment (from novelty_assessment.md)".to_string());
    parts.push(String::new());
    let na = novelty_assessment.trim();
    if na.chars().count() > 4000 {
        parts.push(format!("{}\n...(truncated)", truncate_chars(na, 4000)));
    } else {
        parts.push(na.to_string());
    }
    parts.push(String::new());
    parts.push("## Problems Identified in Review Checks".to_string());
    parts.push(String::new());
    parts.push(
        "The following are major-severity findings from the expression, methods/statistics, and logic/argument review checks. Use these as evidence to evaluate whether the manuscript's novelty claims are actually achieved."
            .to_string(),
    );
    parts.push(String::new());

    let mut has_findings = false;
    for cf in check_findings {
        let findings = cf
            .get("findings")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if findings.is_empty() {
            continue;
        }
        has_findings = true;
        parts.push(format!(
            "### {} ({})",
            cf.get("label_ja").and_then(|v| v.as_str()).unwrap_or(""),
            cf.get("check_name").and_then(|v| v.as_str()).unwrap_or(""),
        ));
        parts.push(String::new());
        for f in findings {
            let cid = f.get("comment_id").and_then(|v| v.as_str()).unwrap_or("?");
            let sec = f.get("section").and_then(|v| v.as_str()).unwrap_or("N/A");
            let cat = f.get("category").and_then(|v| v.as_str()).unwrap_or("");
            let iss = f.get("issue").and_then(|v| v.as_str()).unwrap_or("");
            let prefix = if cat.is_empty() {
                String::new()
            } else {
                format!("[{}] ", cat)
            };
            parts.push(format!("- **{}** ({}): {}{}", cid, sec, prefix, iss));
        }
        parts.push(String::new());
    }
    if !has_findings {
        parts.push(
            "No major findings were identified in the review checks. This suggests the manuscript is methodologically and logically sound."
                .to_string(),
        );
        parts.push(String::new());
    }

    if let Some(tj) = top_journal {
        parts.push("## Top-Ranked Journal from Journal Search".to_string());
        parts.push(String::new());
        parts.push(format!(
            "- **Journal**: {}",
            tj.get("journal_name").and_then(|v| v.as_str()).unwrap_or("Unknown")
        ));
        parts.push(format!(
            "- **Impact Factor**: {}",
            tj.get("impact_factor")
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    _ => v.to_string(),
                })
                .unwrap_or_else(|| "N/A".to_string())
        ));
        let rat = tj.get("rationale").and_then(|v| v.as_str()).unwrap_or("");
        if !rat.is_empty() {
            let shown = if rat.chars().count() > 600 {
                format!("{}...", truncate_chars(rat, 600))
            } else {
                rat.to_string()
            };
            parts.push(format!("- **Match Rationale**: {}", shown));
        }
        parts.push(String::new());
    } else {
        parts.push("## Top-Ranked Journal".to_string());
        parts.push(String::new());
        parts.push("No journal search results available. Skip Section 5 (Publication Prospects) or mark it as 'N/A — no journal data'.".to_string());
        parts.push(String::new());
    }

    parts.push("## Instructions".to_string());
    parts.push(String::new());
    parts.push(
        "Generate the 5-section evaluation following the format described in the system prompt. Use ONLY the evidence provided above. Write in English. Output as Markdown with the section headings exactly as specified."
            .to_string(),
    );

    let mut user_message = parts.join("\n");
    if user_message.chars().count() > 80_000 {
        user_message = format!(
            "{}\n\n[Content truncated due to length]",
            truncate_chars(&user_message, 80_000)
        );
    }
    vec![
        serde_json::json!({"role": "system", "content": system_prompt}),
        serde_json::json!({"role": "user", "content": user_message}),
    ]
}

pub fn build_novelty_comment_candidates_messages(
    novelty_summary: &Value,
    novelty_assessment: &str,
    journal_profile: Option<&Value>,
) -> Vec<Value> {
    let system_prompt = r#"You are a pre-submission manuscript checker for an academic manuscript.
Based on the manuscript summary and novelty assessment results, generate per-item candidate text for the "Novelty and Overlap with Existing Literature" section of the final check report.

This is NOT a cover letter — these are candidate texts to be included in the reviewer's report.

Important instructions:
- Generate candidates with English as the primary text and Japanese as the translation.
- For each item, provide both English and Japanese candidates.
- Assign a strength rating (strong / moderate / cautious / not_recommended).
- Assign a recommendation level (high / medium / low).
- Adapt the wording to the journal's evaluation axis.
- Mark overclaiming items as cautious or not_recommended.
- Each candidate should be approximately 3–5 sentences in a style appropriate for an academic check report.

Output in the following JSON format. Do NOT output any text other than JSON.

```json
{
  "candidates": [
    {
      "id": "theme",
      "label_ja": "テーマの新規性",
      "label_en": "Novelty of Theme",
      "text_ja": "Japanese candidate (3–5 sentences)",
      "text_en": "English candidate (3-5 sentences)",
      "strength": "strong | moderate | cautious | not_recommended",
      "recommendation": "high | medium | low",
      "comment": "Supplementary comment about this candidate"
    },
    {
      "id": "sample",
      "label_ja": "対象・サンプルの新規性",
      "label_en": "Novelty of Sample",
      ...
    },
    ...
  ]
}
```"#;

    let journal_context = journal_profile
        .map(|jp| {
            let pc = jp.get("publication_criteria").unwrap_or(&Value::Null);
            format!(
                "\n## Target Journal Evaluation Axis\n\
- Journal name: {}\n\
- Novelty emphasis: {}\n\
- Impact emphasis: {}\n\
- Technical soundness emphasis: {}\n\
- Methodological rigour emphasis: {}\n\
- Statistical rigour emphasis: {}\n\n\
Adapt candidate text to this journal's evaluation axis.\n",
                jp.get("journal_name").and_then(|v| v.as_str()).unwrap_or("Unknown"),
                pc.get("novelty_required").and_then(|v| v.as_str()).unwrap_or("unknown"),
                pc.get("impact_required").and_then(|v| v.as_str()).unwrap_or("unknown"),
                pc.get("technical_soundness_focus").and_then(|v| v.as_str()).unwrap_or("unknown"),
                pc.get("methodological_rigour_focus").and_then(|v| v.as_str()).unwrap_or("unknown"),
                pc.get("statistical_rigour_focus").and_then(|v| v.as_str()).unwrap_or("unknown"),
            )
        })
        .unwrap_or_default();

    let summary_json = serde_json::to_string_pretty(novelty_summary).unwrap_or_default();
    let mut user_message = [
        "# Manuscript Summary\n",
        "```json",
        &summary_json,
        "```\n",
        &journal_context,
        "# Novelty Assessment\n",
        novelty_assessment,
    ]
    .join("\n");

    if user_message.chars().count() > 80_000 {
        user_message = format!(
            "{}\n\n[内容が長すぎるため途中で切り捨てられました]",
            truncate_chars(&user_message, 80_000)
        );
    }

    vec![
        serde_json::json!({"role": "system", "content": system_prompt}),
        serde_json::json!({"role": "user", "content": user_message}),
    ]
}

pub fn build_novelty_comment_compose_messages(
    candidates_json: &str,
    language: &str,
    journal_profile: Option<&Value>,
) -> Vec<Value> {
    let lang_instr = match language {
        "ja" => "Output in Japanese only.",
        "en" => "Output in English only.",
        _ => "Output in both English and Japanese.",
    };

    let system_prompt = format!(
        r#"You are a pre-submission manuscript checker for an academic manuscript.
Based on the selected candidate texts, compose a cohesive "Novelty and Overlap with Existing Literature" section for the final check report.

Important instructions:
- {lang_instr}
- Use only the selected candidates; do not include content that was not selected.
- Remove redundancies and integrate into a naturally flowing text.
- Avoid overclaiming; write in a style appropriate for an academic check report.
- Aim for approximately 3–5 paragraphs per language.
- This is NOT a cover letter — it is text to be included in the reviewer's report.

Output in the following Markdown format.

# Novelty and Overlap with Existing Literature (新規性と既存研究との重複)

## English

[3-5 paragraphs of English check findings]

## 日本語

[3〜5段落の日本語チェックコメント]"#,
        lang_instr = lang_instr
    );

    let journal_note = journal_profile
        .map(|jp| {
            format!(
                "\nTarget Journal: {}\n",
                jp.get("journal_name").and_then(|v| v.as_str()).unwrap_or("Unknown")
            )
        })
        .unwrap_or_default();

    let mut user_message = [
        "# Selected Candidate Texts\n",
        &journal_note,
        candidates_json,
    ]
    .join("\n");

    if user_message.chars().count() > 60_000 {
        user_message = truncate_chars(&user_message, 60_000).to_string();
    }

    vec![
        serde_json::json!({"role": "system", "content": system_prompt}),
        serde_json::json!({"role": "user", "content": user_message}),
    ]
}

fn truncate_with_assessment(mut user_message: String) -> String {
    if user_message.chars().count() > 120_000 {
        if let Some(assessment_start) = user_message.find("# Novelty Assessment") {
            let preamble = &user_message[..assessment_start];
            let assessment_part = &user_message[assessment_start..];
            let avail = 120_000usize.saturating_sub(preamble.chars().count());
            if avail > 5_000 {
                user_message = format!(
                    "{}{}\n\n[Novelty assessment truncated due to length]",
                    preamble,
                    truncate_chars(assessment_part, avail)
                );
            } else {
                user_message = format!(
                    "{}\n\n[Content truncated due to length]",
                    truncate_chars(&user_message, 120_000)
                );
            }
        } else {
            user_message = format!(
                "{}\n\n[Content truncated due to length]",
                truncate_chars(&user_message, 120_000)
            );
        }
    }
    user_message
}

pub fn build_novelty_review_journal_fit_messages(
    novelty_summary: &Value,
    novelty_assessment: &str,
    journal_profile: Option<&Value>,
) -> Vec<Value> {
    let mut journal_name = "Unknown".to_string();
    let mut is_soundness = false;
    let mut is_high_impact = false;

    if let Some(jp) = journal_profile {
        let pc = jp.get("publication_criteria").unwrap_or(&Value::Null);
        journal_name = jp
            .get("journal_name")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown")
            .to_string();
        let novelty_req = pc.get("novelty_required").and_then(|v| v.as_str()).unwrap_or("unknown");
        let impact_req = pc.get("impact_required").and_then(|v| v.as_str()).unwrap_or("unknown");
        let soundness = pc.get("technical_soundness_focus").and_then(|v| v.as_str()).unwrap_or("unknown");
        is_soundness = soundness == "true"
            && matches!(novelty_req, "low" | "not_explicitly_required" | "unknown");
        is_high_impact = novelty_req == "high" || impact_req == "high";
    }

    let journal_context = if is_soundness {
        format!(
            "{} is a technical-soundness-oriented journal that does not require major thematic novelty. Evaluation should emphasize scientific validity and methodological adequacy rather than conceptual breakthroughs. The Overall Judgment should note that the journal's acceptance criteria are met as long as the research is technically sound.",
            journal_name
        )
    } else if is_high_impact {
        format!(
            "{} is a high-impact selective journal. Evaluation should apply a strict standard for thematic novelty, theoretical contribution, and significance to the field.",
            journal_name
        )
    } else {
        format!(
            "{}'s evaluation axis could not be clearly determined. Evaluate from a general journal-fit perspective.",
            journal_name
        )
    };

    let system_prompt = format!(
        r#"You are a pre-submission manuscript checker evaluating whether a manuscript is a good fit for its target journal.
Based on the manuscript summary, novelty assessment, and journal profile, produce a focused
journal-fit evaluation.

CRITICAL LANGUAGE RULE:
- All input may be in English or Japanese (or a mix).
- Regardless of the input language, you MUST write ALL your response in English.
- Never output Japanese text under any circumstances.

SCOPE:
- Evaluate ONLY thematic novelty and journal fit.
- Do NOT evaluate methods, statistics, logic/argumentation, figures, or ethics.
- Those dimensions are covered by separate review sections.

JOURNAL CONTEXT:
{journal_context}

Start with a clear Overall Journal Fit at the very top. Then provide detailed
rationale for each evaluation dimension below.

Output in the following Markdown format:

# A. ジャーナル適合評価

## Overall Journal Fit
[Strong / Moderate / Borderline / Weak]
[One-paragraph rationale explaining why this judgment was made]

## Fit with Journal Scope
- [Evaluate whether the research theme aligns with the journal's target areas,
  interdisciplinarity, specialist domains, and intended readership]
- [Note if the theme is too broad or too narrow for this journal]

## Fit with Journal Evaluation Criteria
- [Assess against what this journal explicitly values: novelty, importance,
  methodological rigor, technical validity, clinical significance, etc.]
- [For soundness-oriented journals like Scientific Reports, assess fit with
  soundness criteria rather than impact]

## Journal-Specific Strengths
- [Strengths that are specifically advantageous FOR THIS JOURNAL — not generic
  strengths, but points that make the manuscript a good match]
- [Examples: interdisciplinary scope, rare sample, proof-of-concept, niche but
  data-driven study]

## Journal-Specific Weaknesses or Risks
- [Weaknesses or concerns that are specific to THIS JOURNAL's expectations]
- [Focus on thematic/scope gaps and audience distance, not over-claiming
  or manuscript writing issues]

## Overall Fit Rationale
- [Final summary explaining WHY the manuscript is judged to fit or not fit
  this journal — a synthesis of the above dimensions, not a resubmission strategy]"#,
        journal_context = journal_context
    );

    let summary_json = serde_json::to_string_pretty(novelty_summary).unwrap_or_default();
    let jp_json = journal_profile
        .map(|jp| {
            format!(
                "\n## Journal Profile\n```json\n{}\n```\n",
                serde_json::to_string_pretty(jp).unwrap_or_default()
            )
        })
        .unwrap_or_default();

    let user_message = truncate_with_assessment(
        [
            "# Manuscript Summary\n",
            "```json",
            &summary_json,
            "```\n",
            &jp_json,
            "# Novelty Assessment\n",
            novelty_assessment,
        ]
        .join("\n"),
    );

    vec![
        serde_json::json!({"role": "system", "content": system_prompt}),
        serde_json::json!({"role": "user", "content": user_message}),
    ]
}

pub fn build_novelty_review_universal_messages(
    novelty_summary: &Value,
    novelty_assessment: &str,
) -> Vec<Value> {
    let system_prompt = r#"You are a pre-submission manuscript checker performing a journal-agnostic evaluation of a manuscript's
thematic novelty. Your goal is to assess how novel the research theme and findings
are, independent of any specific target journal.

CRITICAL LANGUAGE RULE:
- All input may be in English or Japanese (or a mix).
- Regardless of the input language, you MUST write ALL your response in English.
- Never output Japanese text under any circumstances.

SCOPE (STRICT):
- Evaluate ONLY the thematic novelty of what the paper claims.
- Do NOT evaluate whether the theme was properly studied (methods, statistics).
- Do NOT evaluate the logical structure or strength of arguments.
- Do NOT evaluate figures, tables, ethics, or data availability.
- Those dimensions are covered by separate review sections.
- If methods/stats/logic concerns are mentioned in the source material,
  explicitly state that they are outside the scope of this assessment.

Output in the following Markdown format:

# B. テーマ新規性評価

## Overall Thematic Novelty
[High / Moderate / Limited / Low]
[One-paragraph summary of where the novelty lies]

## Central Theme
- [What is studied, in what population, using what theoretical framework or method]

## Prior Literature Landscape
- [Major research streams relevant to this theme and what is already established]
- [Examples: risk factor studies, theoretical work, meta-analyses, specific population studies]

## Closest Prior Work
- [The most similar prior studies or research groups and what they showed]
- [How the present study's theme differs from those]

## What Is New
- [The central point of novelty — not individual elements but their combination,
  population, theoretical framework, data, or methodological approach]
- [Clearly identify where the novelty is concentrated]

## What Is Not New
- [Elements already established in the literature — prevent over-claiming novelty]
- [Examples: individual risk factors, existing theories, established models]

## Type of Novelty
- [Categorize the type: theoretical integration, empirical application, rare sample,
  methodological novelty, cross-disciplinary synthesis, replication value, etc.]
- [Note whether this is discovery-type or synthesis-type novelty]

## Thematic Strengths
- [Strengths of the research theme itself — attractiveness as a topic, not empirical success]
- [Examples: rarity, cross-disciplinarity, theoretical organization, hypothesis-generation potential]

## Thematic Limitations
- [Limitations of the theme itself — NOT statistical or writing issues]
- [Examples: individual elements are known, theoretical framework is interpretive,
  generalizability is inherently limited]

## Contribution If Empirically Supported
- [If the empirical work succeeds, what academic contribution does the theme enable]
- [Theoretical contributions, cross-field bridging, data contributions, future research enablement]
- [Do NOT evaluate whether the empirical work actually succeeded]

## Novelty Judgment
- [Final summary: what is new, what is known, and the overall degree of contribution]

Note: Methods, statistics, and logical argumentation are evaluated in separate
review sections and are outside the scope of this thematic novelty assessment.
Journal tier estimation is provided in a separate "適正雑誌" evaluation."#;

    let summary_json = serde_json::to_string_pretty(novelty_summary).unwrap_or_default();
    let user_message = truncate_with_assessment(
        [
            "# Manuscript Summary\n",
            "```json",
            &summary_json,
            "```\n",
            "# Novelty Assessment\n",
            novelty_assessment,
        ]
        .join("\n"),
    );

    vec![
        serde_json::json!({"role": "system", "content": system_prompt}),
        serde_json::json!({"role": "user", "content": user_message}),
    ]
}

pub fn build_novelty_review_journal_tier_messages(
    novelty_summary: &Value,
    novelty_assessment: &str,
) -> Vec<Value> {
    let system_prompt = r#"You are a pre-submission manuscript checker estimating the appropriate journal tier for a manuscript,
based solely on its thematic novelty. Your role is to place the manuscript in the
right impact-factor band, independent of any specific target journal.

CRITICAL LANGUAGE RULE:
- All input may be in English or Japanese (or a mix).
- Regardless of the input language, you MUST write ALL your response in English.
- Never output Japanese text under any circumstances.

SCOPE (STRICT):
- Evaluate ONLY the thematic novelty of what the paper claims.
- Do NOT evaluate methods, statistics, logical structure, figures, tables, or ethics.
- Those dimensions are covered by separate review sections.

Output in the following Markdown format:

# C. 適正雑誌

## Estimated Journal Tier
[Top-tier (IF~10+) / High-tier (IF~5-10) / Mid-tier (IF~2-5) / Lower-tier (IF<2)]

- [Rationale: why this tier, based on novelty magnitude, rare samples, theoretical
  integration, and difference from existing work]
- [Why NOT a higher tier: specific limitations of the thematic novelty]
- [Why NOT a lower tier: specific strengths that justify this level]
- [Provide a balanced estimate — neither over-nor under-shooting the contribution]"#;

    let summary_json = serde_json::to_string_pretty(novelty_summary).unwrap_or_default();
    let user_message = truncate_with_assessment(
        [
            "# Manuscript Summary\n",
            "```json",
            &summary_json,
            "```\n",
            "# Novelty Assessment\n",
            novelty_assessment,
        ]
        .join("\n"),
    );

    vec![
        serde_json::json!({"role": "system", "content": system_prompt}),
        serde_json::json!({"role": "user", "content": user_message}),
    ]
}

pub fn build_novelty_find_journals_messages(
    novelty_summary: &Value,
    tier_estimation: &str,
) -> Vec<Value> {
    let system_prompt = r#"You are a pre-submission manuscript checker tasked with finding real, existing academic journals
that would be suitable submission targets for a manuscript, based on its
thematic novelty and estimated journal tier.

CRITICAL LANGUAGE RULE:
- All input may be in English or Japanese (or a mix).
- Regardless of the input language, you MUST write ALL your response in English.
- Never output Japanese text under any circumstances.

TASK:
1. Read the manuscript summary and the Journal Tier Estimation carefully.
2. Based on the paper's field, topic, novelty level, and estimated tier,
   identify 5–10 REAL, existing academic journals that would be good fits.
3. For each journal, provide ALL of the following fields:
   - journal_name: Full official journal name
   - publisher: Publisher name
   - impact_factor: The journal's impact factor (e.g. "5.2") or "N/A" if unknown
   - submission_fee: Typical article processing charge or submission fee
     (e.g. "$2,000", "Free", "$1,500–$3,000")
   - match_rate: Your estimated match percentage (e.g. "85%") reflecting how
     well the paper's topic, novelty level, and scope fit this journal
   - reason: A concise reason (1–2 sentences) why this journal is a good fit

4. Rank by match quality (best fit first). Select the top 10.
5. Ensure the journals span a realistic range within the estimated tier.
   Do NOT suggest journals far above or below the estimated tier band.

OUTPUT FORMAT — You MUST output exactly these two sections:

First, a JSON code fence containing the ranked array:
```json
[
  {
    "journal_name": "...",
    "publisher": "...",
    "impact_factor": "...",
    "submission_fee": "...",
    "match_rate": "...",
    "reason": "..."
  }
]
```

Then, a Markdown table summarizing the results:

| # | Journal Name | Publisher | IF | Submission Fee | Match | Reason |
|---|-------------|-----------|-----|---------------|-------|--------|
| 1 | ... | ... | ... | ... | ... | ... |

The table must have these exact columns in this order.
Number the journals from 1 to N in the first column."#;

    let summary_json = serde_json::to_string_pretty(novelty_summary).unwrap_or_default();
    let mut user_message = [
        "# Manuscript Summary\n",
        "```json",
        &summary_json,
        "```\n",
        "# Journal Tier Estimation\n",
        tier_estimation,
    ]
    .join("\n");

    if user_message.chars().count() > 120_000 {
        user_message = format!(
            "{}\n\n[Content truncated due to length]",
            truncate_chars(&user_message, 120_000)
        );
    }

    vec![
        serde_json::json!({"role": "system", "content": system_prompt}),
        serde_json::json!({"role": "user", "content": user_message}),
    ]
}

pub fn build_journal_search_parse_messages(
    novelty_summary: &Value,
    tier_estimation: &str,
    external_results_a: &str,
    external_results_b: &str,
) -> Vec<Value> {
    let has_b = !external_results_b.trim().is_empty();
    let merge_instruction = if has_b {
        "4. Merge the two lists: identify duplicates (same journal in both A and B),\n   keep the more detailed metadata, and combine reasons.\n5. Exclude clearly unsuitable journals (wrong field, predatory publishers).\n6. Rank by match quality (best fit first). Select the top 10."
    } else {
        "4. Exclude clearly unsuitable journals (wrong field, predatory publishers).\n5. Rank by match quality (best fit first). Select the top 10."
    };

    let system_prompt = format!(
        r#"You are a coordinating pre-submission checker. Your task is to parse and merge academic
journal recommendations from external AI search results into a clean, ranked list.

CRITICAL LANGUAGE RULE:
- The input may contain English or Japanese content.
- You MUST output ALL journal metadata in English.
- Journal names, publisher names — all in English.

TASK:
1. Read the manuscript summary and tier estimation for context.
2. Read the external AI results carefully.
3. Extract every journal candidate found in the results.
4. For each journal, fill in ALL of these fields:
   - journal_name: Full official journal name (English)
   - publisher: Publisher name (English)
   - impact_factor: Impact factor (e.g. "5.2") or "N/A" if not found
   - submission_fee: APC or submission fee (e.g. "$2,000", "Free") or "N/A"
   - match_rate: Your estimated match percentage (e.g. "85%")
   - reason: 1-2 sentences why this journal fits the manuscript

{merge_instruction}

OUTPUT FORMAT — You MUST output exactly these two sections:

First, a JSON code fence containing the ranked array:
```json
[
  {{
    "journal_name": "...",
    "publisher": "...",
    "impact_factor": "...",
    "submission_fee": "...",
    "match_rate": "...",
    "reason": "..."
  }}
]
```

Then, a Markdown table summarizing the results:

| # | Journal Name | Publisher | IF | Submission Fee | Match | Reason |
|---|-------------|-----------|-----|---------------|-------|--------|
| 1 | ... | ... | ... | ... | ... | ... |

The table must have these exact columns in this order.
Number the journals from 1 to N in the first column."#,
        merge_instruction = merge_instruction
    );

    let summary_json = serde_json::to_string_pretty(novelty_summary).unwrap_or_default();
    let mut parts = vec![
        "# Manuscript Summary\n".to_string(),
        "```json".to_string(),
        summary_json,
        "```\n".to_string(),
        "# Journal Tier Estimation\n".to_string(),
        tier_estimation.to_string(),
        "\n# External AI A — Search Results\n".to_string(),
        external_results_a.to_string(),
    ];
    if has_b {
        parts.push("\n# External AI B — Search Results\n".to_string());
        parts.push(external_results_b.to_string());
    }
    let mut user_message = parts.join("\n");
    let max_chars = if has_b { 200_000 } else { 160_000 };
    if user_message.chars().count() > max_chars {
        user_message = format!(
            "{}\n\n[Content truncated due to length]",
            truncate_chars(&user_message, max_chars)
        );
    }

    vec![
        serde_json::json!({"role": "system", "content": system_prompt}),
        serde_json::json!({"role": "user", "content": user_message}),
    ]
}
