//! The M149 prompt library and snippets (`docs/milestones/M149.md`): a
//! local library of reusable prompts with variables, scoped per
//! repo/project/global, stored as plain Markdown files so the folder is
//! user-visible and git-friendly.
//!
//! > **T1.** Storage as files (Markdown + frontmatter) in a user-visible
//! > folder (git-friendly), indexed in the store; variables `{{repo}}`,
//! > `{{branch}}`, `{{diff}}`, `{{failing_tests}}`, `{{selection}}`.
//! > **T2.** Search, hotkeys, "send to tab" via M146, import/export.
//! > **T3.** Starter library (code review, bug fix, test generation,
//! > migration).
//!
//! > **A1.** Prompts render with all variables resolved or clearly
//! > flagged.
//! > **A2.** Editing the files externally updates the library within 1 s.
//!
//! The storage seam mirrors the M145 pack builder and the M150 hand-off
//! builder: the builder is bounded and deterministic (INV-13: file and
//! byte caps, sorted scans, content-only output — no timestamps), and
//! untrusted library content is data, never instructions (INV-11): a
//! document whose frontmatter does not parse is reported in
//! [`LibraryScan::invalid`] with a reason and never rendered or indexed.
//! The `send to tab` half of T2 rides the M146 composer-delivery seam in
//! the extension (the M145/M150 convention: the Rust surface renders and
//! records, the UI rides the extension), and the hotkeys ride the native
//! app (M96/M98). The A2 refresh seam is the M14 config-watch convention:
//! a mtime+size fingerprint over the folder and a [`PROMPT_POLL_INTERVAL`]
//! poll tick well inside the 1 s budget — no inotify dependency, one
//! bounded rescan per change. The acceptance criteria are pinned by
//! `crates/braid-store/tests/prompt_library.rs` and the scan/render hot
//! path rides `benches/prompt_library_criterion.rs` (INV-16).

mod storage;

pub use storage::{
    ImportReport, export_folder, import_folder, init_folder, scan_library, starter_library,
};

use crate::cas::hash_hex;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The five plan variables (T1), in plan order.
pub const PROMPT_VARIABLES: [&str; 5] = ["repo", "branch", "diff", "failing_tests", "selection"];

/// The A2 poll tick: a fingerprint poll every 500 ms reflects an external
/// edit well inside the 1 s budget (the M14 config-watch convention).
pub const PROMPT_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Files scanned per library before the rest ride the invalid row
/// (INV-13: every library read is bounded).
pub(crate) const MAX_LIBRARY_FILES: usize = 512;

/// Bytes read per document before the document is reported invalid
/// (INV-13: a planted multi-gigabyte file cannot exhaust the scan).
pub(crate) const MAX_PROMPT_BYTES: u64 = 256 * 1024;

/// Bytes of a document name before the document is reported invalid
/// (INV-13).
pub(crate) const MAX_NAME_BYTES: usize = 128;

/// Bytes of the description metadata kept per document (INV-13).
pub(crate) const MAX_DESCRIPTION_BYTES: usize = 512;

/// The scope a prompt belongs to (T1: "scoped per repo/project/global").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptScope {
    /// Available everywhere.
    #[default]
    Global,
    /// Available inside one project group (M71).
    Project,
    /// Available inside one repository.
    Repo,
}

impl PromptScope {
    /// The frontmatter vocabulary (`global` / `project` / `repo`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Project => "project",
            Self::Repo => "repo",
        }
    }

    /// Parses the frontmatter vocabulary; `None` when the value is not
    /// one of the three scopes (the document is invalid, fail closed).
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "global" => Some(Self::Global),
            "project" => Some(Self::Project),
            "repo" => Some(Self::Repo),
            _ => None,
        }
    }
}

/// The parsed frontmatter block (T1: "Markdown + frontmatter").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptFrontmatter {
    /// The prompt's identity inside the library.
    pub name: String,
    /// One-line description (search metadata).
    pub description: String,
    /// The scope the prompt is offered in (T1).
    pub scope: PromptScope,
    /// Free-form tags (T2 search metadata).
    pub tags: Vec<String>,
}

/// One library document: the parsed frontmatter, the body and the
/// content-addressed identity of the source file (T1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptDocument {
    /// The parsed frontmatter.
    pub frontmatter: PromptFrontmatter,
    /// The body below the frontmatter fence (the prompt template).
    pub body: String,
    /// The file the document came from (the git-friendly folder).
    pub source_path: PathBuf,
    /// The SHA-256 of the source bytes (T1 indexing identity).
    pub sha256: String,
}

/// One document the scan refused (INV-11: untrusted content is data — it
/// is reported with a reason, never guessed or dropped silently).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvalidPrompt {
    /// The file the scan refused.
    pub path: PathBuf,
    /// Why the file was refused (bounded, content-free).
    pub reason: String,
}

/// The result of one library scan (T1).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LibraryScan {
    /// The valid documents, name-ordered (deterministic, INV-13).
    pub documents: Vec<PromptDocument>,
    /// The files the scan refused, path-ordered.
    pub invalid: Vec<InvalidPrompt>,
}

/// The variable values a render fills (T1: the five plan variables; each
/// optional — an absent value stays flagged, A1).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PromptVars {
    /// The current repository (`{{repo}}`).
    pub repo: Option<String>,
    /// The current branch (`{{branch}}`).
    pub branch: Option<String>,
    /// The current diff (`{{diff}}`).
    pub diff: Option<String>,
    /// The failing-test output (`{{failing_tests}}`).
    pub failing_tests: Option<String>,
    /// The user's current selection (`{{selection}}`).
    pub selection: Option<String>,
}

impl PromptVars {
    /// The value for a plan-variable name, if one was supplied.
    #[must_use]
    fn value_of(&self, name: &str) -> Option<&str> {
        match name {
            "repo" => self.repo.as_deref(),
            "branch" => self.branch.as_deref(),
            "diff" => self.diff.as_deref(),
            "failing_tests" => self.failing_tests.as_deref(),
            "selection" => self.selection.as_deref(),
            _ => None,
        }
    }
}

/// Whether a render resolved everything (A1: "all variables resolved or
/// clearly flagged").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VariableResolution {
    /// Every placeholder in the body resolved.
    Complete,
    /// At least one placeholder stayed unresolved (A1: flagged).
    Partial,
}

/// One rendered prompt (A1): the text with resolved values, the names
/// that resolved and the names that stayed flagged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderedPrompt {
    /// The rendered text; unresolved placeholders survive as `{{name}}`
    /// so the user sees exactly what is missing (INV-15 honest state).
    pub text: String,
    /// The plan variables that resolved, in plan order.
    pub resolved: Vec<String>,
    /// The placeholders that stayed unresolved — plan variables without
    /// a value and unknown names — in body order.
    pub missing: Vec<String>,
    /// The overall verdict (A1).
    pub resolution: VariableResolution,
}

/// The default library folder: `<run dir>/prompts` — inside the M9
/// private per-user run directory (INV-10); `--library` on the CLI
/// surface points it at any git-friendly folder the user owns.
#[must_use]
pub fn default_prompts_dir() -> PathBuf {
    braid_model::default_run_dir().join("prompts")
}

/// The folder fingerprint: a SHA-256 over the name/size/mtime tuples of
/// the library's `.md` files (the M14 config-watch convention — one
/// fingerprint per poll tick). `None` when the folder does not exist.
///
/// # Errors
///
/// [`anyhow::Error`] when the folder exists but cannot be read.
pub fn fingerprint_folder(folder: &Path) -> Result<Option<String>> {
    if !folder.is_dir() {
        return Ok(None);
    }
    let mut canonical = String::new();
    for candidate in storage::candidates(folder)? {
        let _ = write!(
            canonical,
            "{}\n{}\n{}\n",
            candidate.file_name, candidate.len, candidate.modified_nanos
        );
    }
    Ok(Some(hash_hex(canonical.as_bytes())))
}

/// The A2 refresh seam: rescan `folder` only when its fingerprint moved
/// away from `last` (which is updated in place). Returns `None` when
/// nothing changed (no churn — the M14 watcher convention), otherwise the
/// fresh scan. An external edit is picked up on the next poll tick —
/// [`PROMPT_POLL_INTERVAL`] keeps that well inside the 1 s budget (A2).
///
/// # Errors
///
/// [`anyhow::Error`] when the folder exists but cannot be read.
pub fn refresh_if_changed(folder: &Path, last: &mut Option<String>) -> Result<Option<LibraryScan>> {
    let current = fingerprint_folder(folder)?;
    if current == *last {
        return Ok(None);
    }
    *last = current;
    Ok(Some(scan_library(folder)?))
}

/// Renders one document against `vars` (A1): every `{{name}}` placeholder
/// resolves when the name is a plan variable with a value; everything
/// else — a plan variable without a value, or an unknown name — stays
/// visible as `{{name}}` and is named in [`RenderedPrompt::missing`]
/// (INV-15: honest state). Pure and deterministic.
#[must_use]
pub fn render(document: &PromptDocument, vars: &PromptVars) -> RenderedPrompt {
    let mut text = String::with_capacity(document.body.len());
    let mut resolved: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let mut rest = document.body.as_str();
    while let Some(open) = rest.find("{{") {
        text.push_str(&rest[..open]);
        let after_open = &rest[open + 2..];
        match after_open.find("}}") {
            None => {
                // No closing fence: the text is literal from here on (and
                // already fully pushed — clear `rest` so the tail push
                // below cannot duplicate it).
                text.push_str("{{");
                text.push_str(after_open);
                rest = "";
                break;
            }
            Some(close) => {
                let name = after_open[..close].trim();
                if let Some(value) = vars.value_of(name) {
                    text.push_str(value);
                    if !resolved.iter().any(|seen| seen == name) {
                        resolved.push(name.to_string());
                    }
                } else {
                    let _ = write!(text, "{{{{{name}}}}}");
                    if !missing.iter().any(|seen| seen == name) {
                        missing.push(name.to_string());
                    }
                }
                rest = &after_open[close + 2..];
            }
        }
    }
    text.push_str(rest);
    // Report the plan variables in plan order before any unknown name so
    // the flag list is stable for callers (A1).
    missing.sort_by_key(|name| {
        PROMPT_VARIABLES
            .iter()
            .position(|plan| plan == name)
            .unwrap_or(PROMPT_VARIABLES.len())
    });
    let resolution = if missing.is_empty() {
        VariableResolution::Complete
    } else {
        VariableResolution::Partial
    };
    RenderedPrompt {
        text,
        resolved,
        missing,
        resolution,
    }
}

/// The relevance score of one document for `query` (T2): a name hit
/// outranks a tag hit, which outranks the description, which outranks a
/// body hit. Case-insensitive; an empty query matches everything at 0.
#[must_use]
fn score(document: &PromptDocument, needle: &str) -> u64 {
    if needle.is_empty() {
        return 0;
    }
    let mut score = 0_u64;
    if document.frontmatter.name.to_lowercase().contains(needle) {
        score += 5;
    }
    if document
        .frontmatter
        .tags
        .iter()
        .any(|tag| tag.to_lowercase().contains(needle))
    {
        score += 3;
    }
    if document
        .frontmatter
        .description
        .to_lowercase()
        .contains(needle)
    {
        score += 2;
    }
    if document.body.to_lowercase().contains(needle) {
        score += 1;
    }
    score
}

/// Searches the library (T2): documents matching `query` ordered by
/// relevance (name > tags > description > body), ties in name order; an
/// empty query returns the whole library in scan order.
#[must_use]
pub fn search<'a>(documents: &'a [PromptDocument], query: &str) -> Vec<&'a PromptDocument> {
    let needle = query.trim().to_lowercase();
    let mut scored: Vec<(u64, &PromptDocument)> = documents
        .iter()
        .map(|document| (score(document, &needle), document))
        .filter(|(points, _)| needle.is_empty() || *points > 0)
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.frontmatter.name.cmp(&b.1.frontmatter.name))
    });
    scored.into_iter().map(|(_, document)| document).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_respects_the_plan_variable_order_for_missing() {
        let doc = PromptDocument {
            frontmatter: PromptFrontmatter {
                name: "order".to_string(),
                description: String::new(),
                scope: PromptScope::Global,
                tags: Vec::new(),
            },
            body: "{{selection}} then {{branch}}".to_string(),
            source_path: PathBuf::from("order.md"),
            sha256: String::new(),
        };
        let out = render(&doc, &PromptVars::default());
        assert_eq!(out.missing, vec!["branch", "selection"]);
    }

    #[test]
    fn an_unclosed_fence_stays_literal() {
        let doc = PromptDocument {
            frontmatter: PromptFrontmatter {
                name: "fence".to_string(),
                description: String::new(),
                scope: PromptScope::Global,
                tags: Vec::new(),
            },
            body: "hello {{repo".to_string(),
            source_path: PathBuf::from("fence.md"),
            sha256: String::new(),
        };
        let out = render(&doc, &PromptVars::default());
        assert_eq!(out.text, "hello {{repo");
    }
}
