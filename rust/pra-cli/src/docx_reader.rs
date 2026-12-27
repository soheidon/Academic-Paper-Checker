//! Pure-Rust DOCX reader & preprocessing module (`zip` + `quick-xml`).
//!
//! Mirrors `python/peer_review_assistant/preprocess/__init__.py` including:
//! - OOXML `word/document.xml` paragraph extraction with inline equations (`m:t`)
//! - `word/styles.xml` styleId -> display name resolution
//! - Punctuation-based sentence splitting & numbering
//! - Section splitting with heading stack, longest-keyword classification,
//!   implicit subheading promotion, and parent-child aggregation map
//! - Math Unicode -> ASCII normalization for LLM consumption

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result};
use quick_xml::events::Event;
use quick_xml::Reader;
use regex::Regex;
use serde::{Deserialize, Serialize};
use zip::ZipArchive;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Paragraph {
    pub index: usize,
    pub text: String,
    pub style: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractResult {
    pub paragraph_count: usize,
    pub character_count: usize,
    pub paragraphs: Vec<Paragraph>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NumberedSentence {
    pub sentence_number: usize,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NumberedParagraph {
    pub index: usize,
    pub paragraph_number: usize,
    pub text: String,
    pub style: Option<String>,
    pub sentence_count: usize,
    pub sentences: Vec<NumberedSentence>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NumberingResult {
    pub paragraph_count: usize,
    pub sentence_count: usize,
    pub paragraphs: Vec<NumberedParagraph>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Section {
    pub name: String,
    pub heading: Option<String>,
    pub paragraphs: Vec<Paragraph>,
    pub start_paragraph: usize,
    pub end_paragraph: usize,
    pub level: Option<i32>,
    pub parent_section: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitSectionsResult {
    pub section_count: usize,
    pub sections: Vec<Section>,
}

pub struct ParentChildMap {
    pub has_subsections: HashMap<String, bool>,
    pub children_of: HashMap<String, Vec<Section>>,
}

/// Extract local name (stripping XML namespace prefix like `w:` or `m:`).
fn local_name(raw: &[u8]) -> &[u8] {
    match raw.iter().position(|&b| b == b':') {
        Some(pos) => &raw[pos + 1..],
        None => raw,
    }
}

fn tag_prefix(raw: &[u8]) -> &[u8] {
    match raw.iter().position(|&b| b == b':') {
        Some(pos) => &raw[..pos],
        None => b"",
    }
}

/// Parse `word/styles.xml` into a `styleId -> name` map (e.g., `"Heading1" -> "Heading 1"`).
fn parse_styles_xml(xml: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut reader = Reader::from_str(xml);
    let mut in_style = false;
    let mut cur_id: Option<String> = None;
    let mut cur_name: Option<String> = None;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                if local_name(e.name().as_ref()) == b"style" {
                    in_style = true;
                    cur_id = None;
                    cur_name = None;
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == b"styleId" {
                            if let Ok(v) = attr.unescape_value() {
                                cur_id = Some(v.into_owned());
                            }
                        }
                    }
                } else if in_style && local_name(e.name().as_ref()) == b"name" {
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == b"val" {
                            if let Ok(v) = attr.unescape_value() {
                                cur_name = Some(v.into_owned());
                            }
                        }
                    }
                }
            }
            Ok(Event::Empty(e)) => {
                if in_style && local_name(e.name().as_ref()) == b"name" {
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == b"val" {
                            if let Ok(v) = attr.unescape_value() {
                                cur_name = Some(v.into_owned());
                            }
                        }
                    }
                }
            }
            Ok(Event::End(e)) => {
                if local_name(e.name().as_ref()) == b"style" {
                    if let (Some(id), Some(name)) = (cur_id.take(), cur_name.take()) {
                        map.insert(id, name);
                    }
                    in_style = false;
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }
    map
}

/// Normalize style names from `word/styles.xml` to match `python-docx` conventions
/// (e.g. `"heading 1"` -> `"Heading 1"`, `"Title"` -> `"Title"`).
fn normalize_style_name(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    match lower.as_str() {
        "heading 1" => "Heading 1".to_string(),
        "heading 2" => "Heading 2".to_string(),
        "heading 3" => "Heading 3".to_string(),
        "heading 4" => "Heading 4".to_string(),
        "title" => "Title".to_string(),
        "normal" => "Normal".to_string(),
        _ => name.trim().to_string(),
    }
}

/// Parse `word/document.xml` extracting paragraphs with text from both `w:t` and `m:t`.
pub fn parse_document_xml(xml: &str, styles: &HashMap<String, String>) -> Result<ExtractResult> {
    let mut reader = Reader::from_str(xml);
    // Preserve whitespace inside <w:t> / <m:t>
    reader.config_mut().trim_text(false);

    let mut paragraphs: Vec<Paragraph> = Vec::new();
    let mut in_body = false;
    let mut tbl_depth: usize = 0;
    let mut para_depth: usize = 0;
    let mut cur_text = String::new();
    let mut cur_style: Option<String> = None;
    let mut in_text_elem = false;
    let mut char_count = 0usize;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let raw = e.name();
                let raw_bytes = raw.as_ref();
                let loc = local_name(raw_bytes);
                let pref = tag_prefix(raw_bytes);

                if loc == b"body" && (pref == b"w" || pref.is_empty()) {
                    in_body = true;
                } else if in_body && loc == b"tbl" && (pref == b"w" || pref.is_empty()) {
                    tbl_depth += 1;
                } else if in_body && tbl_depth == 0 && loc == b"p" && (pref == b"w" || pref.is_empty()) {
                    if para_depth == 0 {
                        cur_text.clear();
                        cur_style = None;
                    }
                    para_depth += 1;
                } else if para_depth > 0 && loc == b"pStyle" {
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == b"val" {
                            if let Ok(v) = attr.unescape_value() {
                                let id = v.into_owned();
                                let resolved = styles
                                    .get(&id)
                                    .map(|s| normalize_style_name(s))
                                    .unwrap_or_else(|| normalize_style_name(&id));
                                cur_style = Some(resolved);
                            }
                        }
                    }
                } else if para_depth > 0
                    && loc == b"t"
                    && (pref == b"w" || pref == b"m" || pref.is_empty())
                {
                    in_text_elem = true;
                }
            }
            Ok(Event::Empty(e)) => {
                let raw = e.name();
                let raw_bytes = raw.as_ref();
                let loc = local_name(raw_bytes);
                let pref = tag_prefix(raw_bytes);

                if in_body
                    && tbl_depth == 0
                    && loc == b"p"
                    && (pref == b"w" || pref.is_empty())
                    && para_depth == 0
                {
                    paragraphs.push(Paragraph {
                        index: paragraphs.len(),
                        text: String::new(),
                        style: None,
                    });
                } else if para_depth > 0 && loc == b"pStyle" {
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == b"val" {
                            if let Ok(v) = attr.unescape_value() {
                                let id = v.into_owned();
                                let resolved = styles
                                    .get(&id)
                                    .map(|s| normalize_style_name(s))
                                    .unwrap_or_else(|| normalize_style_name(&id));
                                cur_style = Some(resolved);
                            }
                        }
                    }
                } else if para_depth > 0 && loc == b"tab" && (pref == b"w" || pref.is_empty()) {
                    cur_text.push('\t');
                } else if para_depth > 0
                    && (loc == b"br" || loc == b"cr")
                    && (pref == b"w" || pref.is_empty())
                {
                    cur_text.push('\n');
                }
            }
            Ok(Event::Text(e)) => {
                if in_text_elem {
                    if let Ok(txt) = e.unescape() {
                        cur_text.push_str(&txt);
                    }
                }
            }
            Ok(Event::End(e)) => {
                let raw = e.name();
                let raw_bytes = raw.as_ref();
                let loc = local_name(raw_bytes);
                let pref = tag_prefix(raw_bytes);

                if loc == b"t" && (pref == b"w" || pref == b"m" || pref.is_empty()) {
                    in_text_elem = false;
                } else if in_body && tbl_depth == 0 && loc == b"p" && (pref == b"w" || pref.is_empty()) && para_depth > 0 {
                    para_depth -= 1;
                    if para_depth == 0 {
                        let text = std::mem::take(&mut cur_text);
                        char_count += text.chars().count();
                        paragraphs.push(Paragraph {
                            index: paragraphs.len(),
                            text,
                            style: cur_style.take(),
                        });
                    }
                } else if in_body && loc == b"tbl" && (pref == b"w" || pref.is_empty()) && tbl_depth > 0 {
                    tbl_depth -= 1;
                } else if loc == b"body" && (pref == b"w" || pref.is_empty()) {
                    in_body = false;
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(anyhow::anyhow!("XML parse error in document.xml: {}", e)),
            _ => {}
        }
    }

    Ok(ExtractResult {
        paragraph_count: paragraphs.len(),
        character_count: char_count,
        paragraphs,
    })
}

/// Extract paragraphs and styles from a `.docx` file on disk.
pub fn extract_docx_text(docx_path: &Path) -> Result<ExtractResult> {
    let file = File::open(docx_path)
        .with_context(|| format!("Failed to open docx: {}", docx_path.display()))?;
    let mut archive = ZipArchive::new(file)
        .with_context(|| format!("Invalid docx zip archive: {}", docx_path.display()))?;

    let styles = match archive.by_name("word/styles.xml") {
        Ok(mut f) => {
            let mut s = String::new();
            let _ = f.read_to_string(&mut s);
            parse_styles_xml(&s)
        }
        Err(_) => HashMap::new(),
    };

    let mut doc_xml = String::new();
    {
        let mut f = archive
            .by_name("word/document.xml")
            .context("Missing word/document.xml inside docx archive")?;
        f.read_to_string(&mut doc_xml)
            .context("Failed to read word/document.xml as UTF-8")?;
    }

    parse_document_xml(&doc_xml, &styles)
}

pub fn split_sentences(text: &str) -> Vec<String> {
    if text.trim().is_empty() {
        return vec![text.to_string()];
    }
    let re = Regex::new(r"[^。．.！!？?\n]+[。．.！!？?\n]?").expect("valid sentence regex");
    let sentences: Vec<String> = re
        .find_iter(text)
        .map(|m| m.as_str().trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if sentences.is_empty() {
        vec![text.to_string()]
    } else {
        sentences
    }
}

pub fn number_paragraphs_and_sentences(paragraphs: &[Paragraph]) -> NumberingResult {
    let mut result = Vec::with_capacity(paragraphs.len());
    let mut total_sentences = 0usize;

    for (i, para) in paragraphs.iter().enumerate() {
        let raw = split_sentences(&para.text);
        let sentences: Vec<NumberedSentence> = raw
            .into_iter()
            .enumerate()
            .map(|(j, s)| NumberedSentence {
                sentence_number: j + 1,
                text: s,
            })
            .collect();
        total_sentences += sentences.len();
        result.push(NumberedParagraph {
            index: para.index,
            paragraph_number: i + 1,
            text: para.text.clone(),
            style: para.style.clone(),
            sentence_count: sentences.len(),
            sentences,
        });
    }

    NumberingResult {
        paragraph_count: result.len(),
        sentence_count: total_sentences,
        paragraphs: result,
    }
}

const SECTION_KEYWORDS: &[(&str, &[&str])] = &[
    ("abstract", &["abstract", "summary", "概要", "要旨"]),
    (
        "introduction",
        &[
            "introduction",
            "intro",
            "background",
            "はじめに",
            "序論",
            "緒言",
            "背景",
        ],
    ),
    ("aim_objective", &["aim", "objective", "purpose", "目的", "目標"]),
    (
        "methods",
        &[
            "method",
            "methods",
            "materials and methods",
            "participants and methods",
            "statistical analyses",
            "experimental",
            "方法",
            "実験",
            "手法",
        ],
    ),
    ("results", &["results", "result", "findings", "結果"]),
    ("discussion", &["discussion", "考察", "議論"]),
    (
        "conclusion",
        &[
            "conclusion",
            "conclusions",
            "concluding remarks",
            "結論",
            "総括",
        ],
    ),
    (
        "references",
        &["references", "bibliography", "参考文献", "引用文献", "文献"],
    ),
    (
        "acknowledgements",
        &["acknowledgements", "acknowledgments", "謝辞"],
    ),
    (
        "competing_interests",
        &[
            "competing interests",
            "conflict of interest",
            "利益相反",
            "競合利益",
        ],
    ),
    (
        "data_availability",
        &[
            "data availability",
            "data and code availability",
            "データ利用可能性",
        ],
    ),
];

fn classify_section(heading_text: &str) -> Option<&'static str> {
    let lower = heading_text.to_lowercase();
    let lower = lower.trim();
    let mut best_match: Option<&'static str> = None;
    let mut best_len = 0usize;
    for &(name, keywords) in SECTION_KEYWORDS {
        for &kw in keywords {
            if !kw.is_empty() && lower.contains(kw) && kw.chars().count() > best_len {
                best_match = Some(name);
                best_len = kw.chars().count();
            }
        }
    }
    best_match
}

fn heading_level(style: &str) -> Option<i32> {
    match style {
        "Title" => Some(0),
        "Heading 1" => Some(1),
        "Heading 2" => Some(2),
        "Heading 3" => Some(3),
        _ => None,
    }
}

fn is_heading_style(style: &str) -> bool {
    matches!(style, "Title" | "Heading 1" | "Heading 2" | "Heading 3")
}

pub fn safe_section_name(heading_text: &str) -> String {
    let lower = heading_text.trim().to_lowercase();
    let re = Regex::new(r"[^a-z0-9]+").expect("valid regex");
    let replaced = re.replace_all(&lower, "_");
    let trimmed = replaced.trim_matches('_');
    if trimmed.is_empty() {
        "section".to_string()
    } else {
        trimmed.to_string()
    }
}

fn looks_like_subheading(text: &str, index: usize, all_paragraphs: &[Paragraph]) -> bool {
    let t = text.trim();
    if t.is_empty() || t.chars().count() > 120 {
        return false;
    }
    if t.ends_with(['.', '。', '．', '!', '！', '?', '？']) {
        return false;
    }
    if index >= all_paragraphs.len().saturating_sub(1) {
        return false;
    }
    let next_len = all_paragraphs[index + 1].text.trim().chars().count();
    if next_len < 50 {
        if index + 2 < all_paragraphs.len() {
            let next_next_len = all_paragraphs[index + 2].text.trim().chars().count();
            if next_next_len < 50 {
                return false;
            }
        } else {
            return false;
        }
    }
    let prefix_chars: String = t.chars().take(t.chars().count().saturating_sub(1)).collect();
    if prefix_chars.contains('.') || prefix_chars.contains('。') {
        return false;
    }
    true
}

fn resolve_implicit_subheadings(sections: Vec<Section>) -> Vec<Section> {
    let mut expanded: Vec<Section> = Vec::new();

    for mut sec in sections {
        let parent_level = sec.level.unwrap_or(0);
        if parent_level < 1 || sec.paragraphs.len() < 2 {
            expanded.push(sec);
            continue;
        }
        let has_heading_paras = sec
            .paragraphs
            .iter()
            .any(|p| p.style.as_deref().is_some_and(is_heading_style));
        if has_heading_paras {
            expanded.push(sec);
            continue;
        }

        let mut groups: Vec<(Option<String>, Vec<Paragraph>)> = Vec::new();
        let mut cur_heading: Option<String> = None;
        let mut cur_paras: Vec<Paragraph> = Vec::new();

        for (i, para) in sec.paragraphs.iter().enumerate() {
            let style = para.style.as_deref().unwrap_or("");
            if is_heading_style(style) {
                if !cur_paras.is_empty() || cur_heading.is_some() {
                    groups.push((cur_heading.take(), std::mem::take(&mut cur_paras)));
                }
                cur_heading = Some(para.text.trim().to_string());
            } else if looks_like_subheading(&para.text, i, &sec.paragraphs) {
                if !cur_paras.is_empty() || cur_heading.is_some() {
                    groups.push((cur_heading.take(), std::mem::take(&mut cur_paras)));
                }
                cur_heading = Some(para.text.trim().to_string());
            } else {
                cur_paras.push(para.clone());
            }
        }
        if !cur_paras.is_empty() || cur_heading.is_some() {
            groups.push((cur_heading, cur_paras));
        }

        if groups.len() <= 1 {
            expanded.push(sec);
            continue;
        }

        let parent_name = sec.name.clone();
        let mut iter = groups.into_iter();
        if let Some((_, first_paras)) = iter.next() {
            sec.paragraphs = first_paras;
            expanded.push(sec);
        }

        for (heading_opt, sub_paras) in iter {
            if sub_paras.is_empty() {
                continue;
            }
            let heading = heading_opt.unwrap_or_else(|| {
                sub_paras[0]
                    .text
                    .chars()
                    .take(50)
                    .collect::<String>()
            });
            let base_name = safe_section_name(&heading);
            let existing: HashSet<String> = expanded.iter().map(|s| s.name.clone()).collect();
            let mut child_name = base_name.clone();
            let mut counter = 2usize;
            while existing.contains(&child_name) {
                child_name = format!("{}_{}", base_name, counter);
                counter += 1;
            }
            let start = sub_paras[0].index;
            let end = sub_paras.last().map(|p| p.index).unwrap_or(start);
            expanded.push(Section {
                name: child_name,
                heading: Some(heading),
                paragraphs: sub_paras,
                start_paragraph: start,
                end_paragraph: end,
                level: Some(parent_level + 1),
                parent_section: Some(parent_name.clone()),
            });
        }
    }

    expanded.sort_by_key(|s| s.start_paragraph);
    let len = expanded.len();
    for i in 0..len {
        if i + 1 < len {
            let next_start = expanded[i + 1].start_paragraph;
            expanded[i].end_paragraph = next_start.saturating_sub(1);
        } else if let Some(last) = expanded[i].paragraphs.last() {
            expanded[i].end_paragraph = last.index;
        }
    }
    expanded
}

pub fn split_sections(paragraphs: &[Paragraph]) -> SplitSectionsResult {
    let mut heading_stack: Vec<(i32, String)> = Vec::new();
    let mut sections: Vec<Section> = Vec::new();
    let mut current = Section {
        name: "preamble".to_string(),
        heading: None,
        paragraphs: Vec::new(),
        start_paragraph: 0,
        end_paragraph: 0,
        level: None,
        parent_section: None,
    };

    for para in paragraphs {
        let style = para.style.as_deref().unwrap_or("");
        let is_heading = is_heading_style(style) && !para.text.trim().is_empty();
        let should_split = is_heading && (!current.paragraphs.is_empty() || current.heading.is_some());

        if should_split {
            sections.push(current);
            let level = heading_level(style).unwrap_or(1);
            let name = classify_section(&para.text)
                .map(String::from)
                .unwrap_or_else(|| safe_section_name(&para.text));
            while let Some((top_lv, _)) = heading_stack.last() {
                if *top_lv >= level {
                    heading_stack.pop();
                } else {
                    break;
                }
            }
            let parent = heading_stack.last().map(|(_, n)| n.clone());
            heading_stack.push((level, name.clone()));
            current = Section {
                name,
                heading: Some(para.text.trim().to_string()),
                paragraphs: Vec::new(),
                start_paragraph: para.index,
                end_paragraph: para.index,
                level: Some(level),
                parent_section: parent,
            };
        } else {
            current.paragraphs.push(para.clone());
        }
    }
    sections.push(current);

    let len = sections.len();
    for i in 0..len {
        if i + 1 < len {
            sections[i].end_paragraph = sections[i + 1].start_paragraph.saturating_sub(1);
        } else {
            sections[i].end_paragraph = paragraphs.last().map(|p| p.index).unwrap_or(0);
        }
    }

    let resolved = resolve_implicit_subheadings(sections);
    SplitSectionsResult {
        section_count: resolved.len(),
        sections: resolved,
    }
}

pub fn build_parent_child_map(sections: &[Section]) -> ParentChildMap {
    let mut has_subsections = HashMap::new();
    let mut children_of: HashMap<String, Vec<Section>> = HashMap::new();
    for s in sections {
        has_subsections.insert(s.name.clone(), false);
    }
    for s in sections {
        if let Some(parent) = &s.parent_section {
            has_subsections.insert(parent.clone(), true);
            children_of.entry(parent.clone()).or_default().push(s.clone());
        }
    }
    ParentChildMap {
        has_subsections,
        children_of,
    }
}

pub fn normalize_math_unicode(text: &str) -> String {
    const MAP: &[(&str, &str)] = &[
        ("α", "alpha"),
        ("β", "beta"),
        ("γ", "gamma"),
        ("δ", "delta"),
        ("ε", "epsilon"),
        ("η", "eta"),
        ("θ", "theta"),
        ("μ", "mu"),
        ("σ", "sigma"),
        ("τ", "tau"),
        ("χ", "chi"),
        ("ω", "omega"),
        ("Δ", "Delta"),
        ("Σ", "Sigma"),
        ("¹", "^1"),
        ("²", "^2"),
        ("³", "^3"),
        ("±", "+/-"),
        ("×", "x"),
        ("≤", "<="),
        ("≥", ">="),
    ];
    let mut out = text.to_string();
    for &(sym, rep) in MAP {
        out = out.replace(sym, rep);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_document_xml_with_equations_and_styles() {
        let styles_xml = r#"
            <w:styles>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/></w:style>
              <w:style w:type="paragraph" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#;
        let doc_xml = r#"
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
                        xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math">
              <w:body>
                <w:p>
                  <w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
                  <w:r><w:t>Introduction</w:t></w:r>
                </w:p>
                <w:p>
                  <w:pPr><w:pStyle w:val="Normal"/></w:pPr>
                  <w:r><w:t>Mean is </w:t></w:r>
                  <m:oMath><m:r><m:t>α=0.05</m:t></m:r></m:oMath>
                  <w:r><w:t>.</w:t></w:r>
                </w:p>
              </w:body>
            </w:document>"#;

        let styles = parse_styles_xml(styles_xml);
        let res = parse_document_xml(doc_xml, &styles).unwrap();
        assert_eq!(res.paragraph_count, 2);
        assert_eq!(res.paragraphs[0].style.as_deref(), Some("Heading 1"));
        assert_eq!(res.paragraphs[0].text, "Introduction");
        assert_eq!(res.paragraphs[1].text, "Mean is α=0.05.");
    }

    #[test]
    fn test_split_sentences_and_numbering() {
        let paras = vec![Paragraph {
            index: 0,
            text: "First sentence. Second sentence! 第三文。".to_string(),
            style: Some("Normal".to_string()),
        }];
        let num = number_paragraphs_and_sentences(&paras);
        assert_eq!(num.paragraph_count, 1);
        assert_eq!(num.sentence_count, 3);
        assert_eq!(num.paragraphs[0].sentences[0].text, "First sentence.");
        assert_eq!(num.paragraphs[0].sentences[2].text, "第三文。");
    }

    #[test]
    fn test_split_sections_hierarchy() {
        let paras = vec![
            Paragraph { index: 0, text: "Paper Title".into(), style: Some("Title".into()) },
            Paragraph { index: 1, text: "Methods".into(), style: Some("Heading 1".into()) },
            Paragraph { index: 2, text: "We recruited 100 subjects.".into(), style: Some("Normal".into()) },
            Paragraph { index: 3, text: "Statistical Analyses".into(), style: Some("Heading 2".into()) },
            Paragraph { index: 4, text: "We used t-tests.".into(), style: Some("Normal".into()) },
        ];
        let res = split_sections(&paras);
        assert!(res.section_count >= 3);
        let methods = res.sections.iter().find(|s| s.name == "methods").unwrap();
        assert_eq!(methods.level, Some(1));
        assert_eq!(methods.paragraphs.len(), 1);
        let stat = res.sections.iter().find(|s| s.heading.as_deref() == Some("Statistical Analyses")).unwrap();
        assert_eq!(stat.parent_section.as_deref(), Some("methods"));
    }

    #[test]
    fn test_normalize_math_unicode() {
        assert_eq!(normalize_math_unicode("α ≤ β ± γ × 10²"), "alpha <= beta +/- gamma x 10^2");
    }

    #[test]
    fn test_skips_table_paragraphs_and_preserves_line_breaks() {
        let doc_xml = r#"
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p>
                  <w:r><w:t>Line 1</w:t><w:br/><w:t>Line 2</w:t><w:cr/><w:t>Line 3</w:t></w:r>
                </w:p>
                <w:tbl>
                  <w:tr><w:tc><w:p><w:r><w:t>Inside table</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p>
                  <w:r><w:t>After table.</w:t></w:r>
                </w:p>
              </w:body>
            </w:document>"#;
        let res = parse_document_xml(doc_xml, &HashMap::new()).unwrap();
        assert_eq!(res.paragraph_count, 2);
        assert_eq!(res.paragraphs[0].text, "Line 1\nLine 2\nLine 3");
        assert_eq!(res.paragraphs[1].text, "After table.");
    }
}
