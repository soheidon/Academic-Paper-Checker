use clap::{Parser, Subcommand};

/// Academic Paper Checker — Rust CLI (pra-cli-rs)
///
/// Incrementally replaces the Python `pra-cli` backend.
/// Each migrated module becomes a subcommand here.
#[derive(Parser)]
#[command(name = "pra-cli-rs", version = env!("CARGO_PKG_VERSION"))]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Parse and repair JSON from an LLM response string.
    /// Reads the raw response from --input, writes parsed JSON to --output.
    ParseLlmJson {
        #[arg(long)]
        input: String,

        #[arg(long)]
        output: String,
    },

    /// Convert a markdown review document to plain text.
    /// Reads markdown from --input, writes plain text to --output.
    ConvertMdToTxt {
        #[arg(long)]
        input: String,

        #[arg(long)]
        output: String,

        #[arg(long, default_value = "en")]
        lang: String,
    },

    /// Merge individual reviewer raw.json files into a unified section result.
    /// Reads from <project>/outputs/<check>/, writes merged.section.json to
    /// <project>/results/merge/<check>/.
    MergeSection {
        #[arg(long)]
        project: String,

        #[arg(long)]
        check: String,
    },

    /// Normalize manuscript section headings to canonical names using
    /// journal-specific aliases and position-based disambiguation rules.
    /// Reads section map from --input and journal profile from --journal,
    /// writes normalized result to --output.
    NormalizeSections {
        #[arg(long)]
        input: String,

        #[arg(long)]
        output: String,

        /// Optional journal profile JSON file. If omitted, works without aliases.
        #[arg(long)]
        journal: Option<String>,
    },

    /// Convert final review markdown to a .docx file.
    /// Reads markdown from --input, writes .docx to --output.
    ConvertMdToDocx {
        #[arg(long)]
        input: String,

        #[arg(long)]
        output: String,

        #[arg(long, default_value = "en")]
        lang: String,
    },

    /// Generate the final review document from all check outputs.
    /// Reads merged.section.json from outputs/<check>/ and produces
    /// final_review.md, comments_to_authors.md, confidential_comments.md,
    /// recommendation.md, audit_trail.json, and optionally DOCX/TXT.
    FinalMerge {
        #[arg(long)]
        project: String,

        #[arg(long, default_value = "en")]
        lang: String,

        #[arg(long, default_value = "all")]
        format: String,
    },

    /// Verify the Rust CLI is functional.
    Healthcheck,

    /// Check whether an environment variable is set (without revealing its value).
    CheckEnv {
        #[arg(long)]
        name: String,
    },

    /// Create a new project working folder structure.
    InitProject {
        #[arg(long)]
        project: String,
    },

    /// Validate input .docx and optional .pdf files without copying.
    ValidateInput {
        #[arg(long)]
        docx: String,

        #[arg(long)]
        pdf: Option<String>,
    },

    /// Delete all cached results for a specific check so it can be re-run.
    ClearCheck {
        #[arg(long)]
        project: String,

        #[arg(long)]
        check: String,
    },

    /// Delete the Japanese translation for a specific section.
    DeleteSectionTranslationJa {
        #[arg(long)]
        project: String,

        #[arg(long = "section-id")]
        section_id: String,
    },

    /// Delete ALL Japanese section translations.
    DeleteAllSectionTranslationsJa {
        #[arg(long)]
        project: String,
    },

    /// Validate input files and copy them into project/source/.
    AttachSource {
        #[arg(long)]
        project: String,

        #[arg(long)]
        docx: String,

        #[arg(long)]
        pdf: Option<String>,
    },

    /// Attach supplemental files (figures, tables, etc.) to the project.
    AttachSupplemental {
        #[arg(long)]
        project: String,

        #[arg(long = "files", required = true)]
        files: Vec<String>,
    },

    /// Move a finding from one check's merged.section.json to another.
    MoveFinding {
        #[arg(long)]
        project: String,

        #[arg(long = "source-check")]
        source_check: String,

        #[arg(long = "dest-check")]
        dest_check: String,

        #[arg(long = "finding-id")]
        finding_id: String,
    },

    /// Open a log file with the OS default application.
    CitationOpenLog {
        #[arg(long)]
        project: String,

        #[arg(long = "log-name")]
        log_name: String,
    },

    /// Extract text and paragraph structure from source/manuscript.docx.
    PreprocessDocx {
        #[arg(long)]
        project: String,
    },

    /// Add paragraph and sentence numbers to extracted manuscript text.
    PreprocessNumbering {
        #[arg(long)]
        project: String,
    },

    /// Split manuscript into sections based on heading styles.
    PreprocessSections {
        #[arg(long)]
        project: String,
    },

    /// Extract and split references and in-text citation markers.
    ExtractCitations {
        #[arg(long)]
        project: String,
    },

    /// Accept a manually selected database candidate for a reference.
    AcceptReferenceCandidate {
        #[arg(long)]
        project: String,

        #[arg(long = "reference-id")]
        reference_id: String,

        #[arg(long = "candidate-id")]
        candidate_id: String,
    },

    /// Accept a reference as-is without a database candidate.
    AcceptReferenceAsIs {
        #[arg(long)]
        project: String,

        #[arg(long = "reference-id")]
        reference_id: String,

        #[arg(long, default_value = "")]
        reason: String,
    },

    /// Accept an LLM-repaired reference candidate.
    AcceptLlmReferenceCandidate {
        #[arg(long)]
        project: String,

        #[arg(long = "reference-id")]
        reference_id: String,
    },

    /// Accept an LLM search result as the verified reference.
    AcceptLlmSearchResult {
        #[arg(long)]
        project: String,

        #[arg(long = "reference-id")]
        reference_id: String,
    },

    /// Defer a reference for later review.
    DeferReference {
        #[arg(long)]
        project: String,

        #[arg(long = "reference-id")]
        reference_id: String,

        #[arg(long)]
        reason: String,

        #[arg(long, default_value = "")]
        note: String,
    },

    /// Export unmatched references as CSV or JSON for analysis.
    CitationDbUnmatchedExport {
        #[arg(long)]
        project: String,

        #[arg(long, default_value = "csv")]
        format: String,
    },

    /// Lightweight connection test against the Google Books API.
    TestGoogleBooks {
        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
    },

    /// Test connection to PubMed / NCBI E-utilities API.
    TestPubmed {
        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,

        #[arg(long)]
        email: Option<String>,

        #[arg(long = "email-env")]
        email_env: Option<String>,

        #[arg(long)]
        tool: Option<String>,
    },

    /// Test connection to Semantic Scholar API.
    TestSemanticScholar {
        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
    },

    /// Test connection to an external database (e.g., pubmed).
    TestDb {
        #[arg(long)]
        db: String,

        #[arg(long, default_value = "cancer")]
        query: String,
    },

    /// Verify references against the Crossref REST API.
    CitationDbCrossref {
        #[arg(long)]
        project: String,
    },

    /// Verify references against PubMed / NCBI E-utilities API.
    CitationDbPubmed {
        #[arg(long)]
        project: String,
    },

    /// Verify references against Semantic Scholar Academic Graph API.
    CitationDbSemanticScholar {
        #[arg(long)]
        project: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
    },

    /// Verify references against CiNii Research API.
    CitationDbCinii {
        #[arg(long)]
        project: String,

        #[arg(long)]
        appid: Option<String>,
    },

    /// Search Google Books for book-like unmatched references.
    CitationDbGoogleBooks {
        #[arg(long)]
        project: String,

        #[arg(long = "max-results", default_value_t = 5)]
        max_results: usize,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
    },

    /// Manually search candidates for a single reference against a selected DB source.
    SearchReferenceCandidates {
        #[arg(long)]
        project: String,

        #[arg(long = "reference-id")]
        reference_id: String,

        #[arg(long)]
        source: String,

        #[arg(long, default_value = "title,author,year")]
        fields: String,

        #[arg(long = "max-results", default_value_t = 5)]
        max_results: usize,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
    },

    /// Test connection to an OpenAI-compatible LLM endpoint.
    TestLlm {
        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,

        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,

        #[arg(long)]
        temperature: Option<f64>,
    },

    /// Run an LLM review check on the manuscript.
    RunCheck {
        #[arg(long)]
        project: String,

        #[arg(long)]
        check: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,

        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,

        #[arg(long)]
        temperature: Option<f64>,
    },

    /// Generate a concrete solution suggestion for a specific review finding.
    SuggestSolution {
        #[arg(long)]
        project: String,

        #[arg(long)]
        check: String,

        #[arg(long)]
        slot: String,

        #[arg(long = "finding-id")]
        finding_id: String,

        #[arg(long = "default-prompt")]
        default_prompt: String,

        #[arg(long = "additional-prompt", default_value = "")]
        additional_prompt: String,

        #[arg(long = "include-in-output", default_value_t = false)]
        include_in_output: bool,

        #[arg(long = "system-prompt", default_value = "")]
        system_prompt: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url", default_value = "")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,

        #[arg(long, default_value_t = 0.3)]
        temperature: f64,

        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,
    },

    /// Generate an accept/reject verdict based on all review check findings.
    GenerateVerdict {
        #[arg(long)]
        project: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,

        #[arg(long = "verdict-only", default_value_t = false)]
        verdict_only: bool,
    },

    /// Generate Reasoning, Key Strengths, and Key Concerns based on an existing Verdict.
    GenerateVerdictDetail {
        #[arg(long)]
        project: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
    },

    /// Apply user instructions to edit the verdict detail.
    EditVerdict {
        #[arg(long)]
        project: String,

        #[arg(long)]
        instruction: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
    },

    /// Translate a check result (summary + findings) from English to Japanese.
    TranslateCheckResult {
        #[arg(long)]
        project: String,

        #[arg(long)]
        check: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
    },

    /// Translate external_check.json reasoning fields to Japanese.
    TranslateExternalCheck {
        #[arg(long)]
        project: String,

        #[arg(long)]
        check: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url", default_value = "")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,

        #[arg(long, default_value_t = 0.0)]
        temperature: f64,
    },

    /// Translate untranslated external check and reevaluation reasoning to Japanese.
    TranslateCardJa {
        #[arg(long)]
        project: String,

        #[arg(long)]
        check: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url", default_value = "")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,

        #[arg(long, default_value_t = 0.0)]
        temperature: f64,
    },

    /// Translate final result markdown content from English to Japanese.
    TranslateResultContent {
        #[arg(long)]
        project: String,

        #[arg(long)]
        kind: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
    },

    /// Apply user instructions to edit overall_assessment.md.
    EditResultContent {
        #[arg(long)]
        project: String,

        #[arg(long)]
        instruction: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
    },

    /// Translate manuscript sections from English to Japanese with SHA-256 staleness tracking.
    TranslateSectionsJa {
        #[arg(long)]
        project: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,

        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,

        #[arg(long)]
        temperature: Option<f64>,

        #[arg(long, default_value_t = false)]
        force: bool,

        #[arg(long = "section-id")]
        section_id: Option<String>,
    },

    /// Translate novelty check content from English to Japanese.
    TranslateNoveltyContent {
        #[arg(long)]
        project: String,

        #[arg(long)]
        kind: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
    },

    /// Re-evaluate disputed findings using a reviewer LLM as adjudicator.
    ReEvaluate {
        #[arg(long)]
        project: String,

        #[arg(long)]
        check: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,

        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,

        #[arg(long)]
        temperature: Option<f64>,
    },

    /// Compose the final overall assessment from selected candidates.
    OverallAssessmentCompose {
        #[arg(long)]
        project: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url", default_value = "")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,

        #[arg(long = "selected-ids", default_value = "")]
        selected_ids: String,

        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,
    },

    /// Generate Deep Research prompt(s) from novelty_summary.json.
    NoveltyDeepResearchPrompt {
        #[arg(long)]
        project: String,

        #[arg(long = "target-journal", default_value = "")]
        target_journal: String,

        #[arg(long = "prompt-kind", default_value = "both")]
        prompt_kind: String,
    },

    /// Generate external AI journal search prompt from novelty summary and tier estimation.
    NoveltyJournalSearchPrompt {
        #[arg(long)]
        project: String,
    },

    /// Extract paper summary and multi-angle novelty candidates via LLM.
    NoveltySummarize {
        #[arg(long)]
        project: String,

        #[arg(long = "target-journal", default_value = "")]
        target_journal: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,

        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,
    },

    /// Translate the Reason column of the journal candidates table to Japanese.
    NoveltyJournalSearchTranslate {
        #[arg(long)]
        project: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,

        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,

        #[arg(long)]
        temperature: Option<f64>,
    },

    /// Merge two Deep Research results (A and B) via LLM.
    NoveltyMergeResearch {
        #[arg(long)]
        project: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,

        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,
    },

    /// Assess novelty using Deep Research results and journal profile.
    NoveltyAssess {
        #[arg(long)]
        project: String,

        #[arg(long = "target-journal", default_value = "")]
        target_journal: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,

        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,
    },

    /// Evaluate whether the manuscript actually achieves its claimed novelty.
    NoveltyAchievement {
        #[arg(long)]
        project: String,

        #[arg(long)]
        slot: String,

        #[arg(long)]
        provider: String,

        #[arg(long = "base-url", default_value = "")]
        base_url: String,

        #[arg(long)]
        model: String,

        #[arg(long = "api-key")]
        api_key: Option<String>,

        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,

        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,
    },

    /// Generate per-item novelty review comment candidates.
    NoveltyReviewCommentCandidates {
        #[arg(long)]
        project: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        provider: String,
        #[arg(long = "base-url")]
        base_url: String,
        #[arg(long)]
        model: String,
        #[arg(long = "api-key")]
        api_key: Option<String>,
        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,
    },

    /// Compose final novelty review comment from selected candidates.
    NoveltyReviewCommentCompose {
        #[arg(long)]
        project: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        provider: String,
        #[arg(long = "base-url")]
        base_url: String,
        #[arg(long)]
        model: String,
        #[arg(long = "api-key")]
        api_key: Option<String>,
        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
        #[arg(long, default_value = "both")]
        language: String,
        #[arg(long = "selected-ids", default_value = "")]
        selected_ids: String,
        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,
    },

    /// Auto-generate candidates and compose novelty review comment.
    NoveltyReviewCommentAuto {
        #[arg(long)]
        project: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        provider: String,
        #[arg(long = "base-url")]
        base_url: String,
        #[arg(long)]
        model: String,
        #[arg(long = "api-key")]
        api_key: Option<String>,
        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
        #[arg(long, default_value = "both")]
        language: String,
        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,
    },

    /// Generate journal-fit assessment for the review checks panel.
    NoveltyReviewJournalFit {
        #[arg(long)]
        project: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        provider: String,
        #[arg(long = "base-url")]
        base_url: String,
        #[arg(long)]
        model: String,
        #[arg(long = "api-key")]
        api_key: Option<String>,
        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,
        #[arg(long)]
        temperature: Option<f64>,
    },

    /// Generate universal thematic novelty assessment for the review checks panel.
    NoveltyReviewUniversal {
        #[arg(long)]
        project: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        provider: String,
        #[arg(long = "base-url")]
        base_url: String,
        #[arg(long)]
        model: String,
        #[arg(long = "api-key")]
        api_key: Option<String>,
        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,
        #[arg(long)]
        temperature: Option<f64>,
    },

    /// Generate journal tier estimation for the review checks panel.
    NoveltyReviewJournalTier {
        #[arg(long)]
        project: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        provider: String,
        #[arg(long = "base-url")]
        base_url: String,
        #[arg(long)]
        model: String,
        #[arg(long = "api-key")]
        api_key: Option<String>,
        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,
        #[arg(long)]
        temperature: Option<f64>,
    },

    /// Internal single-call LLM journal finder.
    NoveltyFindJournals {
        #[arg(long)]
        project: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        provider: String,
        #[arg(long = "base-url")]
        base_url: String,
        #[arg(long)]
        model: String,
        #[arg(long = "api-key")]
        api_key: Option<String>,
        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,
        #[arg(long)]
        temperature: Option<f64>,
    },

    /// Parse external AI journal search results (A/B merge).
    NoveltyJournalSearchParse {
        #[arg(long)]
        project: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        provider: String,
        #[arg(long = "base-url")]
        base_url: String,
        #[arg(long)]
        model: String,
        #[arg(long = "api-key")]
        api_key: Option<String>,
        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,
        #[arg(long)]
        temperature: Option<f64>,
    },

    /// Generate candidate blocks for the overall assessment.
    OverallAssessmentCandidates {
        #[arg(long)]
        project: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        provider: String,
        #[arg(long = "base-url", default_value = "")]
        base_url: String,
        #[arg(long)]
        model: String,
        #[arg(long = "api-key")]
        api_key: Option<String>,
        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
        #[arg(long, default_value_t = 0.3)]
        temperature: f64,
        #[arg(long = "thinking-enabled", default_value_t = false)]
        thinking_enabled: bool,
        #[arg(long, default_value = "standard")]
        volume: String,
        #[arg(long)]
        section: Option<String>,
        #[arg(long)]
        focus: Vec<String>,
        #[arg(long, default_value = "neutral")]
        tone: String,
    },

    /// Generate journal_profile.json using LLM research.
    GenerateJournalProfile {
        #[arg(long)]
        project: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        provider: String,
        #[arg(long = "base-url")]
        base_url: String,
        #[arg(long)]
        model: String,
        #[arg(long = "api-key")]
        api_key: Option<String>,
        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
        #[arg(long = "journal-name", default_value = "")]
        journal_name: String,
        #[arg(long = "journal-url", default_value = "")]
        journal_url: String,
        #[arg(long = "article-type", default_value = "Article")]
        article_type: String,
    },

    /// Generate LLM-powered search queries for unmatched references.
    GenerateLlmSearchSuggestions {
        #[arg(long)]
        project: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        provider: String,
        #[arg(long = "base-url")]
        base_url: String,
        #[arg(long)]
        model: String,
        #[arg(long = "api-key")]
        api_key: Option<String>,
        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
    },

    /// Generate per-reference LLM flags for later-check classification.
    GenerateLlmReferenceFlags {
        #[arg(long)]
        project: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        provider: String,
        #[arg(long = "base-url")]
        base_url: String,
        #[arg(long)]
        model: String,
        #[arg(long = "api-key")]
        api_key: Option<String>,
        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
    },

    /// Use LLM to re-parse unmatched/suspicious reference text.
    RepairReferencesLlm {
        #[arg(long)]
        project: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        provider: String,
        #[arg(long = "base-url")]
        base_url: String,
        #[arg(long)]
        model: String,
        #[arg(long = "api-key")]
        api_key: Option<String>,
        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
    },

    /// Use LLM to disambiguate mismatched journal names.
    ResolveJournalsLlm {
        #[arg(long)]
        project: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        provider: String,
        #[arg(long = "base-url")]
        base_url: String,
        #[arg(long)]
        model: String,
        #[arg(long = "api-key")]
        api_key: Option<String>,
        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
    },

    /// Use LLM to identify unmatched references.
    SearchReferencesLlm {
        #[arg(long)]
        project: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        provider: String,
        #[arg(long = "base-url")]
        base_url: String,
        #[arg(long)]
        model: String,
        #[arg(long = "api-key")]
        api_key: Option<String>,
        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
    },

    /// Use LLM to identify a single unmatched reference.
    SearchSingleReferenceLlm {
        #[arg(long)]
        project: String,
        #[arg(long = "reference-id")]
        reference_id: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        provider: String,
        #[arg(long = "base-url")]
        base_url: String,
        #[arg(long)]
        model: String,
        #[arg(long = "api-key")]
        api_key: Option<String>,
        #[arg(long = "api-key-env")]
        api_key_env: Option<String>,
    },

    /// Generate unmatched references review report from DB results.
    CitationDbUnmatchedReport {
        #[arg(long)]
        project: String,
    },

    /// Generate unified citation viewer data JSON for the GUI.
    CitationViewerData {
        #[arg(long)]
        project: String,
    },

    /// Map paragraph numbers to PDF line numbers using PDFium.
    GetLineNumbers {
        #[arg(long)]
        project: String,
    },
}
