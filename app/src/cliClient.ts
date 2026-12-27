/**
 * Centralized CLI dispatcher for Academic Paper Checker.
 *
 * Routes backend subcommands between the Python CLI (`pra-cli`) and the
 * incrementally migrated Rust CLI (`pra-cli-rs`).
 *
 * OS commands (`explorer`, `cmd`) are intentionally NOT routed through this
 * helper and remain explicit calls where needed.
 */

import { Command } from "@tauri-apps/plugin-shell";

export type CliBinary = "pra-cli" | "pra-cli-rs";

/**
 * Subcommands that have been migrated to `pra-cli-rs` and verified against
 * Python CLI argument/output contracts.
 */
export const RUST_MIGRATED_COMMANDS: ReadonlySet<string> = new Set<string>([
  // Phase 1: deterministic modules
  "merge-section",
  "final-merge",
  "normalize-sections",
  "convert-md-to-txt",
  "convert-md-to-docx",
  "parse-llm-json",
  // Phase 2 & 6: project management, local operations, & healthcheck
  "check-env",
  "healthcheck",
  "init-project",
  "validate-input",
  "attach-source",
  "attach-supplemental",
  "clear-check",
  "delete-section-translation-ja",
  "delete-all-section-translations-ja",
  "move-finding",
  "citation-open-log",
  // Phase 3A: docx preprocessing pipeline
  "preprocess-docx",
  "preprocess-numbering",
  "preprocess-sections",
  // Phase 3B/3C: citation extraction, local review actions, reports, & PDF line numbers
  "extract-citations",
  "citation-db-unmatched-report",
  "citation-viewer-data",
  "get-line-numbers",
  "accept-reference-candidate",
  "accept-reference-as-is",
  "accept-llm-reference-candidate",
  "accept-llm-search-result",
  "defer-reference",
  "citation-db-unmatched-export",
  // Phase 4A: literature DB connection tests
  "test-google-books",
  "test-pubmed",
  "test-semantic-scholar",
  "test-db",
  // Phase 4B: literature DB verification clients
  "citation-db-crossref",
  "citation-db-pubmed",
  "citation-db-semantic-scholar",
  // Phase 4C: CiNii & Google Books & manual search
  "citation-db-cinii",
  "citation-db-google-books",
  "search-reference-candidates",
  // Phase 5A: LLM client & core review checks
  "test-llm",
  "run-check",
  // Phase 5B: solution suggestion, verdict, & re-evaluate commands (complete)
  "suggest-solution",
  "generate-verdict",
  "generate-verdict-detail",
  "edit-verdict",
  "re-evaluate",
  "overall-assessment-compose",
  "overall-assessment-candidates",
  // Phase 5C: translation & result edit commands (complete)
  "translate-check-result",
  "translate-external-check",
  "translate-card-ja",
  "translate-result-content",
  "edit-result-content",
  "translate-sections-ja",
  "translate-novelty-content",
  // Phase 5D: journal profile & LLM citation helpers (complete)
  "generate-journal-profile",
  "generate-llm-search-suggestions",
  "generate-llm-reference-flags",
  "repair-references-llm",
  "resolve-journals-llm",
  "search-references-llm",
  "search-single-reference-llm",
  // Phase 5E: novelty commands (complete)
  "novelty-deep-research-prompt",
  "novelty-journal-search-prompt",
  "novelty-summarize",
  "novelty-journal-search-translate",
  "novelty-merge-research",
  "novelty-assess",
  "novelty-achievement",
  "novelty-review-comment-candidates",
  "novelty-review-comment-compose",
  "novelty-review-comment-auto",
  "novelty-review-journal-fit",
  "novelty-review-universal",
  "novelty-review-journal-tier",
  "novelty-find-journals",
  "novelty-journal-search-parse",
]);

/** Tauri externalBin path registered in `tauri.conf.json` and `capabilities/default.json`. */
export const RUST_SIDECAR_NAME = "binaries/pra-cli-rs";

let rustCliEnabled = true;

/** Enable or disable routing migrated subcommands to `pra-cli-rs` at runtime. */
export function setRustCliEnabled(enabled: boolean): void {
  rustCliEnabled = enabled;
}

/** Whether routing migrated subcommands to `pra-cli-rs` is currently enabled. */
export function isRustCliEnabled(): boolean {
  return rustCliEnabled;
}

/** Check whether a subcommand is registered as migrated to Rust. */
export function isRustCommand(subcommand: string): boolean {
  return RUST_MIGRATED_COMMANDS.has(subcommand);
}

/**
 * Decide which backend binary should handle the given subcommand.
 */
export function resolveCliBinary(subcommand: string | undefined): CliBinary {
  if (rustCliEnabled && subcommand && RUST_MIGRATED_COMMANDS.has(subcommand)) {
    return "pra-cli-rs";
  }
  return "pra-cli";
}

/**
 * Create a Tauri shell `Command` for a backend CLI invocation.
 * Drop-in replacement for `Command.create("pra-cli", args)`.
 */
export function createCliCommand(args: string[]): Command<string> {
  const binary = resolveCliBinary(args[0]);
  if (binary === "pra-cli-rs") {
    return Command.sidecar(RUST_SIDECAR_NAME, args);
  }
  return Command.create(binary, args);
}
