//! Deterministic citation reference splitting, in-text citation extraction,
//! and citation context building.
//!
//! Mirrors `python/peer_review_assistant/citations/__init__.py`.

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ParsedReference {
    pub authors: Vec<String>,
    pub year: Option<i32>,
    pub title: Option<String>,
    pub journal: Option<String>,
    pub volume: Option<String>,
    pub issue: Option<String>,
    pub pages: Option<String>,
    pub doi: Option<String>,
    pub pmid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReferenceItem {
    pub reference_id: String,
    pub raw_text: String,
    pub parsed: ParsedReference,
    pub parse_confidence: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReferencesSplit {
    pub total_references: usize,
    pub items: Vec<ReferenceItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InTextCitation {
    pub citation_id: String,
    pub marker_text: String,
    pub format: String,
    pub section: String,
    pub paragraph_number: usize,
    pub sentence_number: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InTextCitations {
    pub total_citations: usize,
    pub items: Vec<InTextCitation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CitationContext {
    pub section: String,
    pub line_start: Option<i32>,
    pub line_end: Option<i32>,
    pub paragraph_start: usize,
    pub sentence_start: usize,
    pub citation_marker: String,
    pub sentence: String,
    pub context_before: String,
    pub context_after: String,
    pub claim_type: Option<String>,
    pub claim_summary: Option<String>,
    pub strength_of_claim: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReferenceContextItem {
    pub reference_id: String,
    pub in_text_citations: Vec<CitationContext>,
    pub reference_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CitationContexts {
    pub items: Vec<ReferenceContextItem>,
}

fn clean_doi(raw: &str) -> String {
    let re = Regex::new(r#"[.,;)\]'\"»]+$"#).expect("valid doi clean regex");
    let mut doi = raw.trim().to_string();
    loop {
        let next = re.replace(&doi, "").to_string();
        if next == doi {
            break;
        }
        doi = next;
    }
    doi
}

fn split_authors(authors_str: &str) -> Vec<String> {
    let et_al_re = Regex::new(r"(?i),?\s*et\s+al\.?\s*$").expect("valid et al regex");
    let initial_re = Regex::new(r"^[A-Z]\.?$").expect("valid initial regex");
    let cleaned = et_al_re.replace(authors_str.trim(), "");
    let mut result: Vec<String> = Vec::new();
    for part in cleaned.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        if initial_re.is_match(part) {
            if let Some(last) = result.last_mut() {
                last.push(' ');
                last.push_str(part);
                continue;
            }
        }
        result.push(part.to_string());
    }
    result
}

/// Split on `". "` followed by an ASCII uppercase letter (equivalent to
/// Python's `re.split(r"\.\s+(?=[A-Z])", text)`).
fn extract_journal_name(text: &str) -> Option<String> {
    let t = text.trim_matches(|c: char| c == '.' || c == ',' || c == ' ');
    if t.is_empty() {
        return None;
    }
    let bytes = t.as_bytes();
    let mut last_split: Option<usize> = None;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'.' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j > i + 1 && j < bytes.len() && bytes[j].is_ascii_uppercase() {
                last_split = Some(j);
                i = j;
                continue;
            }
        }
        i += 1;
    }
    if let Some(idx) = last_split {
        Some(t[idx..].trim().to_string())
    } else {
        Some(t.to_string())
    }
}

fn confidence(parsed: &ParsedReference) -> String {
    let mut filled = 0usize;
    if !parsed.authors.is_empty() {
        filled += 1;
    }
    if parsed.year.is_some() {
        filled += 1;
    }
    for opt in [
        &parsed.title,
        &parsed.journal,
        &parsed.volume,
        &parsed.issue,
        &parsed.pages,
        &parsed.doi,
        &parsed.pmid,
    ] {
        if opt.as_deref().is_some_and(|s| !s.is_empty()) {
            filled += 1;
        }
    }
    if filled >= 6 {
        "high".to_string()
    } else if filled >= 3 {
        "medium".to_string()
    } else {
        "low".to_string()
    }
}

fn parse_reference_line(line: &str) -> ParsedReference {
    let ref_line_re = Regex::new(r"^(.+?)\s*\((\d{4}[a-z]?)\)\.?\s*(.*)$").unwrap();
    let doi_re = Regex::new(r"\b(10\.\d{4,}/[^\s]+)").unwrap();
    let pmid_re = Regex::new(r"(?i)\bPMID:?\s*(\d{8})\b").unwrap();
    let vip_re = Regex::new(r"(\d+)\s*\((\d+)\)\s*,?\s*(\d+[–\-]\d+|\d+)").unwrap();
    let vp_re = Regex::new(r"(\d+)\s*[,，]\s*(\d+[–\-]\d+|\d+)\.?\s*$").unwrap();

    let mut result = ParsedReference::default();
    let Some(caps) = ref_line_re.captures(line) else {
        return result;
    };

    let authors_str = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
    let year_str = caps.get(2).map(|m| m.as_str()).unwrap_or("");
    let rest = caps.get(3).map(|m| m.as_str().trim()).unwrap_or("");

    result.year = year_str.trim_end_matches(['a', 'b']).parse::<i32>().ok();
    result.authors = split_authors(authors_str);

    let doi_m = doi_re.find(rest);
    if let Some(m) = doi_m {
        result.doi = Some(clean_doi(m.as_str()));
    }
    let pmid_m = pmid_re.captures(rest);
    if let Some(c) = &pmid_m {
        result.pmid = c.get(1).map(|m| m.as_str().to_string());
    }

    let rest_stripped = if let Some(m) = doi_m {
        rest[..m.start()].trim_end_matches(['.', ',', ' '])
    } else if let Some(c) = &pmid_m {
        let start = c.get(0).map(|m| m.start()).unwrap_or(rest.len());
        rest[..start].trim_end_matches(['.', ',', ' '])
    } else {
        rest
    };

    if let Some(vip) = vip_re.captures(rest_stripped) {
        result.volume = vip.get(1).map(|m| m.as_str().to_string());
        result.issue = vip.get(2).map(|m| m.as_str().to_string());
        result.pages = vip.get(3).map(|m| m.as_str().to_string());
        let journal_end = vip.get(0).map(|m| m.start()).unwrap_or(0);
        let journal_part = rest_stripped[..journal_end].trim_end_matches(['.', ',', ' ']);
        result.journal = extract_journal_name(journal_part);
        let mut title_part = journal_part;
        if let Some(j) = &result.journal {
            if let Some(pos) = title_part.rfind(j.as_str()) {
                title_part = title_part[..pos].trim_end_matches(['.', ',', ' ']);
            }
        }
        if !title_part.is_empty() {
            result.title = Some(title_part.to_string());
        }
    } else if let Some(vp) = vp_re.captures(rest_stripped) {
        result.volume = vp.get(1).map(|m| m.as_str().to_string());
        result.pages = vp.get(2).map(|m| m.as_str().to_string());
        let journal_end = vp.get(0).map(|m| m.start()).unwrap_or(0);
        let journal_part = rest_stripped[..journal_end].trim_end_matches(['.', ',', ' ']);
        result.journal = extract_journal_name(journal_part);
        let mut title_part = journal_part;
        if let Some(j) = &result.journal {
            if let Some(pos) = title_part.rfind(j.as_str()) {
                title_part = title_part[..pos].trim_end_matches(['.', ',', ' ']);
            }
        }
        if !title_part.is_empty() {
            result.title = Some(title_part.to_string());
        }
    } else {
        result.title = Some(rest_stripped.trim_end_matches('.').to_string());
    }

    result
}

pub fn split_references(references_text: &str) -> ReferencesSplit {
    let mut items = Vec::new();
    for (i, line) in references_text
        .trim()
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .enumerate()
    {
        let parsed = parse_reference_line(line);
        let conf = confidence(&parsed);
        items.push(ReferenceItem {
            reference_id: format!("R{:03}", i + 1),
            raw_text: line.to_string(),
            parsed,
            parse_confidence: conf,
        });
    }
    ReferencesSplit {
        total_references: items.len(),
        items,
    }
}

fn is_author_like(text: &str) -> bool {
    let Some(first) = text.chars().next() else {
        return false;
    };
    if !first.is_uppercase() {
        return false;
    }
    let two_caps = Regex::new(r"[A-Z][a-z]+\s+[A-Z][a-z]+").unwrap();
    text.contains(',')
        || text.to_lowercase().contains("et al")
        || two_caps.is_match(text)
}

fn looks_like_statistic(text: &str) -> bool {
    const PATTERNS: &[&str] = &[
        r"(?i)[FNtT]\s*\(\d+",
        r"(?i)\b[MS]D\s*=",
        r"(?i)\bp\s*[<>=]",
        r"(?i)\bn\s*=",
        r"(?i)\bdf\s*=",
        r"^\d+[\.,]\d+$",
        r"^\d+$",
    ];
    PATTERNS
        .iter()
        .any(|p| Regex::new(p).map(|re| re.is_match(text)).unwrap_or(false))
}

fn find_references_range(section_map: &Value) -> Option<(usize, usize)> {
    let sections = section_map.get("sections")?.as_array()?;
    for sec in sections {
        if sec.get("name").and_then(|v| v.as_str()) == Some("references") {
            let start = sec.get("start_paragraph")?.as_u64()? as usize;
            let end = sec.get("end_paragraph")?.as_u64()? as usize;
            return Some((start, end));
        }
    }
    None
}

fn find_section_for_paragraph(para_index: usize, section_map: &Value) -> String {
    if let Some(sections) = section_map.get("sections").and_then(|v| v.as_array()) {
        for sec in sections {
            if let (Some(s), Some(e), Some(name)) = (
                sec.get("start_paragraph").and_then(|v| v.as_u64()),
                sec.get("end_paragraph").and_then(|v| v.as_u64()),
                sec.get("name").and_then(|v| v.as_str()),
            ) {
                if para_index >= s as usize && para_index <= e as usize {
                    return name.to_string();
                }
            }
        }
    }
    "unknown".to_string()
}

fn find_sentence_for_position(para: &Value, byte_pos: usize, full_text: &str) -> usize {
    let char_pos = full_text[..byte_pos.min(full_text.len())].chars().count();
    let Some(sentences) = para.get("sentences").and_then(|v| v.as_array()) else {
        return 1;
    };
    let mut offset = 0usize;
    for s in sentences {
        let sent_len = s
            .get("text")
            .and_then(|v| v.as_str())
            .map(|t| t.chars().count())
            .unwrap_or(0);
        let snum = s
            .get("sentence_number")
            .and_then(|v| v.as_u64())
            .unwrap_or(1) as usize;
        if char_pos < offset + sent_len + 1 {
            return snum;
        }
        offset += sent_len;
    }
    sentences
        .last()
        .and_then(|s| s.get("sentence_number").and_then(|v| v.as_u64()))
        .map(|n| n as usize)
        .unwrap_or(1)
}

pub fn extract_in_text_citations(ps_map: &Value, section_map: &Value) -> InTextCitations {
    let numbered_re = Regex::new(r"\[(\d+(?:[-,]\d+)*)\]").unwrap();
    let paren_re = Regex::new(r"\(([^()]*?\d{4}[a-z]?)\)").unwrap();
    let bare_re = Regex::new(
        r"([A-Z][a-z]+(?:\s+(?:et\s+al\.?|and\s+[A-Z][a-z]+))?)\s*\((\d{4}[a-z]?)\)",
    )
    .unwrap();

    let ref_range = find_references_range(section_map);
    let mut items = Vec::new();
    let mut counter = 0usize;

    let Some(paragraphs) = ps_map.get("paragraphs").and_then(|v| v.as_array()) else {
        return InTextCitations {
            total_citations: 0,
            items,
        };
    };

    for para in paragraphs {
        let p_idx = para.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        if let Some((rs, re)) = ref_range {
            if p_idx >= rs && p_idx <= re {
                continue;
            }
        }
        let style = para.get("style").and_then(|v| v.as_str()).unwrap_or("");
        if style != "Normal" {
            continue;
        }
        let full_text = para.get("text").and_then(|v| v.as_str()).unwrap_or("");
        let p_num = para
            .get("paragraph_number")
            .and_then(|v| v.as_u64())
            .unwrap_or(p_idx as u64 + 1) as usize;
        let section_name = find_section_for_paragraph(p_idx, section_map);

        for m in numbered_re.find_iter(full_text) {
            counter += 1;
            let sent_num = find_sentence_for_position(para, m.start(), full_text);
            items.push(InTextCitation {
                citation_id: format!("C{:03}", counter),
                marker_text: m.as_str().to_string(),
                format: "numbered".to_string(),
                section: section_name.clone(),
                paragraph_number: p_num,
                sentence_number: sent_num,
            });
        }

        for caps in paren_re.captures_iter(full_text) {
            let inner = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
            if !is_author_like(inner) || looks_like_statistic(inner) {
                continue;
            }
            let start = caps.get(0).map(|m| m.start()).unwrap_or(0);
            counter += 1;
            let sent_num = find_sentence_for_position(para, start, full_text);
            items.push(InTextCitation {
                citation_id: format!("C{:03}", counter),
                marker_text: format!("({})", inner),
                format: "author_year".to_string(),
                section: section_name.clone(),
                paragraph_number: p_num,
                sentence_number: sent_num,
            });
        }

        for m in bare_re.find_iter(full_text) {
            let before = &full_text[..m.start()];
            let open_parens =
                before.matches('(').count() as isize - before.matches(')').count() as isize;
            if open_parens > 0 {
                continue;
            }
            counter += 1;
            let sent_num = find_sentence_for_position(para, m.start(), full_text);
            items.push(InTextCitation {
                citation_id: format!("C{:03}", counter),
                marker_text: m.as_str().to_string(),
                format: "author_year".to_string(),
                section: section_name.clone(),
                paragraph_number: p_num,
                sentence_number: sent_num,
            });
        }
    }

    InTextCitations {
        total_citations: items.len(),
        items,
    }
}

fn extract_citation_number(marker_text: &str) -> Option<usize> {
    let re = Regex::new(r"(\d+)").unwrap();
    re.find(marker_text)?.as_str().parse().ok()
}

fn author_year_matches(marker_text: &str, ref_authors: &[String], ref_year: Option<i32>) -> bool {
    let year_re = Regex::new(r"(\d{4})").unwrap();
    let Some(year_m) = year_re.find(marker_text) else {
        return false;
    };
    let marker_year: i32 = match year_m.as_str().parse() {
        Ok(y) => y,
        Err(_) => return false,
    };
    if let Some(ry) = ref_year {
        if marker_year != ry {
            return false;
        }
    }
    let marker_lower = marker_text.to_lowercase();
    for author in ref_authors {
        let surname = author.split(',').next().unwrap_or("").trim().to_lowercase();
        let surname_first = surname.split_whitespace().next().unwrap_or(&surname);
        if surname_first.chars().count() >= 3 && marker_lower.contains(surname_first) {
            return true;
        }
        if surname.chars().count() >= 3 && marker_lower.contains(&surname) {
            return true;
        }
    }
    false
}

fn build_single_context(cit: &InTextCitation, ps_map: &Value) -> Option<CitationContext> {
    let paragraphs = ps_map.get("paragraphs")?.as_array()?;
    let para = paragraphs.iter().find(|p| {
        p.get("paragraph_number").and_then(|v| v.as_u64()) == Some(cit.paragraph_number as u64)
    })?;
    let sentences = para.get("sentences")?.as_array()?;
    if sentences.is_empty() {
        return None;
    }
    let s_idx = cit.sentence_number.checked_sub(1)?;
    if s_idx >= sentences.len() {
        return None;
    }
    let cited = sentences[s_idx].get("text")?.as_str()?.to_string();
    let context_before = if s_idx > 0 {
        sentences[s_idx - 1]
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    } else {
        String::new()
    };
    let mut context_after = if s_idx + 1 < sentences.len() {
        sentences[s_idx + 1]
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    } else {
        String::new()
    };

    let mut full_sentence = cited.clone();
    let after_trim = context_after.trim();
    if after_trim.starts_with(',') || after_trim.starts_with("et al") {
        full_sentence = format!("{}{}", cited.trim_end(), context_after);
        context_after = if s_idx + 2 < sentences.len() {
            sentences[s_idx + 2]
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        } else {
            String::new()
        };
    }

    Some(CitationContext {
        section: cit.section.clone(),
        line_start: None,
        line_end: None,
        paragraph_start: cit.paragraph_number,
        sentence_start: cit.sentence_number,
        citation_marker: cit.marker_text.clone(),
        sentence: full_sentence,
        context_before,
        context_after,
        claim_type: None,
        claim_summary: None,
        strength_of_claim: None,
    })
}

pub fn build_citation_contexts(
    refs: &ReferencesSplit,
    in_text: &InTextCitations,
    ps_map: &Value,
) -> CitationContexts {
    let mut items = Vec::with_capacity(refs.items.len());
    for r in &refs.items {
        let mut contexts = Vec::new();
        for cit in &in_text.items {
            let matched = if cit.format == "numbered" {
                extract_citation_number(&cit.marker_text)
                    .map(|n| r.reference_id == format!("R{:03}", n))
                    .unwrap_or(false)
            } else {
                author_year_matches(&cit.marker_text, &r.parsed.authors, r.parsed.year)
            };
            if matched {
                if let Some(ctx) = build_single_context(cit, ps_map) {
                    contexts.push(ctx);
                }
            }
        }
        items.push(ReferenceContextItem {
            reference_id: r.reference_id.clone(),
            in_text_citations: contexts,
            reference_text: r.raw_text.clone(),
        });
    }
    CitationContexts { items }
}

pub fn dummy_empty_json() -> Value {
    json!({})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_split_references_with_doi_and_issue() {
        let raw = "Smith, J., Doe, A. (2022). Sample study title. Nature Medicine 28(4), 100-110. 10.1038/s41591-022-0001-x.\n";
        let res = split_references(raw);
        assert_eq!(res.total_references, 1);
        let p = &res.items[0].parsed;
        assert_eq!(res.items[0].reference_id, "R001");
        assert_eq!(p.year, Some(2022));
        assert_eq!(p.volume.as_deref(), Some("28"));
        assert_eq!(p.issue.as_deref(), Some("4"));
        assert_eq!(p.pages.as_deref(), Some("100-110"));
        assert_eq!(p.doi.as_deref(), Some("10.1038/s41591-022-0001-x"));
    }

    #[test]
    fn test_split_references_no_issue_and_pmid() {
        let raw = "Brown, K. (2020). Another paper. Ann Zool Fenn 38, 287-296. PMID: 12345678\n";
        let res = split_references(raw);
        let p = &res.items[0].parsed;
        assert_eq!(p.volume.as_deref(), Some("38"));
        assert_eq!(p.issue, None);
        assert_eq!(p.pages.as_deref(), Some("287-296"));
        assert_eq!(p.pmid.as_deref(), Some("12345678"));
    }

    #[test]
    fn test_extract_in_text_and_contexts() {
        let ps_map = json!({
            "paragraphs": [
                {
                    "index": 0,
                    "paragraph_number": 1,
                    "style": "Normal",
                    "text": "Previous work showed this [1] and Smith et al. (2022) confirmed it (p < 0.05).",
                    "sentences": [
                        {"sentence_number": 1, "text": "Previous work showed this [1] and Smith et al. (2022) confirmed it (p < 0.05)."}
                    ]
                },
                {
                    "index": 1,
                    "paragraph_number": 2,
                    "style": "Normal",
                    "text": "Smith, J. (2022). Title. Journal 1(2), 3-4.",
                    "sentences": [
                        {"sentence_number": 1, "text": "Smith, J. (2022). Title. Journal 1(2), 3-4."}
                    ]
                }
            ]
        });
        let section_map = json!({
            "sections": [
                {"name": "introduction", "start_paragraph": 0, "end_paragraph": 0},
                {"name": "references", "start_paragraph": 1, "end_paragraph": 1}
            ]
        });
        let in_text = extract_in_text_citations(&ps_map, &section_map);
        assert_eq!(in_text.total_citations, 2);
        assert_eq!(in_text.items[0].format, "numbered");
        assert_eq!(in_text.items[1].format, "author_year");

        let refs = split_references("Smith, J. (2022). Title. Journal 1(2), 3-4.");
        let ctxs = build_citation_contexts(&refs, &in_text, &ps_map);
        assert_eq!(ctxs.items.len(), 1);
        assert_eq!(ctxs.items[0].in_text_citations.len(), 2);
    }

    #[test]
    fn test_unicode_sentence_position() {
        let s1 = "先行研究では重要な知見が得られた。";
        let s2 = "この結果は先行研究 [1] と一致する。";
        let full = format!("{} {}", s1, s2);
        let ps_map = json!({
            "paragraphs": [
                {
                    "index": 0,
                    "paragraph_number": 1,
                    "style": "Normal",
                    "text": full,
                    "sentences": [
                        {"sentence_number": 1, "text": s1},
                        {"sentence_number": 2, "text": s2}
                    ]
                }
            ]
        });
        let section_map = json!({
            "sections": [
                {"name": "discussion", "start_paragraph": 0, "end_paragraph": 0}
            ]
        });
        let in_text = extract_in_text_citations(&ps_map, &section_map);
        assert_eq!(in_text.total_citations, 1);
        assert_eq!(in_text.items[0].sentence_number, 2);
        assert_eq!(in_text.items[0].section, "discussion");
    }
}
