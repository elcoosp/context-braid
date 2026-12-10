//! The M145 context-pack builder (`docs/milestones/M145.md`): compact,
//! relevant, safe context bundles — repo map, selected files, diff,
//! recent commits, failing CI output and issue text — sized to a model's
//! token budget, with a deterministic manifest.
//!
//! > **T1.** Components: repo map (tree + key files + symbols), selected
//! > files/ranges, current diff, recent commits, failing CI/test output,
//! > issue text; per-section token budgets, approximate and configurable
//! > per major model family.
//! > **T2.** Rules: respect `.gitignore` and `.braidignore`, secret
//! > scrubbing (M85), binary/LFS exclusion, size caps; deterministic
//! > output with a manifest listing included/excluded items and why.
//! > **T3.** Formats: Markdown (default), XML-tagged, and archive; the
//! > `braid pack` CLI is the first surface (the cockpit UI rides M146).
//! > **T4.** Reproducible snapshots (hash) for provenance.
//!
//! Everything is **bounded and deterministic** (INV-13: bounded
//! resources; INV-11: untrusted content is data): the walk sorts before
//! it renders, every read is capped, output bytes depend only on the
//! request (no timestamps — the T4 hash is reproducible), and a planted
//! secret never reaches any output because every text passes the
//! [`EntrySecretScanner`] hook before inclusion (A2, fail closed). The
//! manifest explains every inclusion and exclusion (A3): ignored
//! subtrees ride one row per skipped directory plus the applied rule
//! list, eligible files dropped for budget ride the aggregate
//! [`PackManifest::budget_skipped`] count, so the manifest itself stays
//! bounded. The acceptance criteria are pinned by
//! `crates/braid-store/tests/pack.rs`; the A1 scale (100 k-file repo,
//! 30 k-token budget, < 3 s) rides `benches/pack_criterion.rs` (INV-16).

use crate::cas::hash_hex;
use crate::inspection::{EntrySecretScanner, SecretHint};
use anyhow::Result;
use gix::glob::Pattern;
use gix::glob::pattern::Case;
use gix::glob::wildmatch;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Symbols extracted per file before the extractor stops (INV-13).
const MAX_EXTRACTED_SYMBOLS: usize = 256;
/// Bytes sniffed for binary content (INV-11: never inline binaries).
const SNIFF_BYTES: usize = 8 * 1024;
/// Bytes read per file for symbol extraction.
const SYMBOL_READ_BYTES: u64 = 256 * 1024;
/// The LFS pointer signature (T2: LFS exclusion).
const LFS_POINTER_PREFIX: &str = "version https://git-lfs.github.com/spec/v1";
/// Ignore/exclusion rows recorded before the manifest stops (INV-13);
/// the aggregate counters carry the rest.
const MAX_EXCLUSION_ROWS: usize = 64;
/// The hex characters of a commit id the pack renders.
const SHORT_ID_CHARS: usize = 12;
/// Key-file basenames the repo map and the budget fill prioritize (T1:
/// "tree + key files").
const KEY_FILE_NAMES: &[&str] = &[
    "cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    "makefile",
    "dockerfile",
    "justfile",
    "pnpm-workspace.yaml",
    "readme.md",
    "readme",
    "changelog.md",
];
/// Source extensions the heuristic symbol extractor understands.
const SYMBOL_EXTS: &[&str] = &["rs", "py", "js", "mjs", "cjs", "ts", "tsx", "jsx", "go"];

/// The major model families the token estimate targets (T1: approximate,
/// configurable). The heuristic chars-per-token ratio is the documented
/// approximation — a per-family tokenizer drops into the
/// [`TokenEstimator`] seam without touching callers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelFamily {
    /// Anthropic Claude models.
    Claude,
    /// `OpenAI` GPT models.
    Gpt,
    /// Google Gemini models.
    Gemini,
    /// Unknown or local models — the conservative estimate.
    Generic,
}

impl ModelFamily {
    /// The stable wire string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Gpt => "gpt",
            Self::Gemini => "gemini",
            Self::Generic => "generic",
        }
    }

    /// The heuristic chars-per-token ratio: close for code-heavy context,
    /// conservative for the unknown family.
    #[must_use]
    pub fn chars_per_token(self) -> u64 {
        match self {
            Self::Claude | Self::Gpt | Self::Gemini => 4,
            Self::Generic => 3,
        }
    }
}

/// The token estimation seam (T1): one implementation per model family.
pub trait TokenEstimator: Send + Sync {
    /// Estimates the token count of `text` (approximate by contract).
    fn estimate_tokens(&self, text: &str) -> u64;
}

/// The default estimator: a fixed chars-per-token ratio per family (T1
/// "approximate, configurable" — no tokenizer crate in `braid-store`,
/// per the M134 dependency-light precedent).
#[derive(Debug, Clone)]
pub struct HeuristicEstimator {
    chars_per_token: u64,
}

impl HeuristicEstimator {
    /// The estimator for `family`.
    #[must_use]
    pub fn for_family(family: ModelFamily) -> Self {
        Self {
            chars_per_token: family.chars_per_token(),
        }
    }
}

impl TokenEstimator for HeuristicEstimator {
    fn estimate_tokens(&self, text: &str) -> u64 {
        let chars = text.chars().count();
        if chars == 0 {
            return 0;
        }
        (chars as u64 / self.chars_per_token).max(1)
    }
}

/// One symbol the extractor found (T1: "symbols" in the repo map).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    /// The symbol name (identifier only, never the line body).
    pub name: String,
    /// What kind of declaration it is.
    pub kind: SymbolKind,
    /// The 1-based source line.
    pub line: u32,
}

/// The declaration vocabulary of the heuristic extractor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolKind {
    /// A function or free procedure.
    Function,
    /// A class declaration.
    Class,
    /// A struct declaration.
    Struct,
    /// An enum declaration.
    Enum,
    /// A trait or interface declaration.
    Trait,
    /// A type or alias declaration.
    Type,
    /// An implementation block.
    Impl,
}

impl SymbolKind {
    /// The stable wire string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Class => "class",
            Self::Struct => "struct",
            Self::Enum => "enum",
            Self::Trait => "trait",
            Self::Type => "type",
            Self::Impl => "impl",
        }
    }
}

/// The symbol-extraction seam (T1 "symbols via tree-sitter"): the
/// default implementation is a bounded line-based scanner; a
/// tree-sitter-backed extractor replaces it without touching callers.
pub trait SymbolExtractor: Send + Sync {
    /// Extracts the symbols of one source file (bounded output).
    fn extract(&self, rel_path: &str, text: &str) -> Vec<Symbol>;
}

/// The default extractor: declaration keywords per language family,
/// line-scoped, identifier-only names (never the line body — INV-11).
#[derive(Debug, Clone, Copy, Default)]
pub struct HeuristicSymbols;

impl SymbolExtractor for HeuristicSymbols {
    fn extract(&self, rel_path: &str, text: &str) -> Vec<Symbol> {
        let lower = rel_path.to_lowercase();
        let ext = lower.rsplit('.').next().unwrap_or("");
        if !SYMBOL_EXTS.contains(&ext) {
            return Vec::new();
        }
        let mut symbols = Vec::new();
        for (index, line) in text.lines().enumerate() {
            if symbols.len() >= MAX_EXTRACTED_SYMBOLS {
                break;
            }
            let Some((kind, name)) = classify_line(line, ext) else {
                continue;
            };
            symbols.push(Symbol {
                name,
                kind,
                line: u32::try_from(index + 1).unwrap_or(u32::MAX),
            });
        }
        symbols
    }
}

/// Classifies one source line into a declaration (bounded, line-scoped).
fn classify_line(line: &str, ext: &str) -> Option<(SymbolKind, String)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") || trimmed.starts_with('#') || trimmed.starts_with("/*") {
        return None;
    }
    // Visibility and export prefixes never change the declaration.
    let body = trimmed
        .strip_prefix("pub(crate) ")
        .or_else(|| trimmed.strip_prefix("pub(super) "))
        .or_else(|| trimmed.strip_prefix("pub "))
        .or_else(|| trimmed.strip_prefix("export default "))
        .or_else(|| trimmed.strip_prefix("export "))
        .unwrap_or(trimmed);
    let (keyword, kind) = if ext == "rs" {
        keyword_of(
            body,
            &[
                ("fn ", SymbolKind::Function),
                ("struct ", SymbolKind::Struct),
                ("enum ", SymbolKind::Enum),
                ("trait ", SymbolKind::Trait),
                ("type ", SymbolKind::Type),
                ("impl ", SymbolKind::Impl),
            ],
        )?
    } else if ext == "py" {
        keyword_of(
            body,
            &[
                ("def ", SymbolKind::Function),
                ("class ", SymbolKind::Class),
            ],
        )?
    } else if ext == "go" {
        keyword_of(
            body,
            &[("func ", SymbolKind::Function), ("type ", SymbolKind::Type)],
        )?
    } else {
        keyword_of(
            body,
            &[
                ("function ", SymbolKind::Function),
                ("class ", SymbolKind::Class),
                ("interface ", SymbolKind::Trait),
                ("type ", SymbolKind::Type),
            ],
        )?
    };
    let rest = body.strip_prefix(keyword)?;
    let name: String = rest
        .chars()
        .skip_while(|ch: &char| ch.is_whitespace())
        .take_while(|ch| ch.is_alphanumeric() || *ch == '_' || *ch == '$')
        .collect();
    if name.is_empty() {
        return None;
    }
    Some((kind, name))
}

/// Finds the first `(keyword, kind)` whose keyword prefixes `body` (the
/// tables are string literals, so keywords are `&'static str`).
fn keyword_of(
    body: &str,
    table: &'static [(&'static str, SymbolKind)],
) -> Option<(&'static str, SymbolKind)> {
    table
        .iter()
        .find(|(keyword, _)| body.starts_with(keyword))
        .map(|(keyword, kind)| (*keyword, *kind))
}

/// The pack output formats (T3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PackFormat {
    /// Markdown (the default).
    Markdown,
    /// XML-tagged.
    Xml,
    /// The archive bundle (PACK.md + manifest.json + included files).
    Archive,
}

impl PackFormat {
    /// The stable wire string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Xml => "xml",
            Self::Archive => "archive",
        }
    }
}

/// The pack sections (T1 components); the budget partitions the total
/// across them exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PackSection {
    /// The repo map (tree + key files + symbols).
    RepoMap,
    /// The selected/sampled files.
    Files,
    /// The provided diff text.
    Diff,
    /// The recent commit subjects.
    Commits,
    /// The failing CI checks summary.
    Ci,
    /// The issue texts.
    Issues,
}

impl PackSection {
    /// The stable wire string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RepoMap => "repo_map",
            Self::Files => "files",
            Self::Diff => "diff",
            Self::Commits => "commits",
            Self::Ci => "ci",
            Self::Issues => "issues",
        }
    }
}

/// The per-section budget weights, in percent (T1: per-section token
/// budgets). The sum must be 100; the rounding remainder lands on
/// `files`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionWeights {
    /// Repo map share.
    pub repo_map: u8,
    /// Files share (also absorbs the rounding remainder).
    pub files: u8,
    /// Diff share.
    pub diff: u8,
    /// Commits share.
    pub commits: u8,
    /// CI share.
    pub ci: u8,
    /// Issues share.
    pub issues: u8,
}

impl Default for SectionWeights {
    fn default() -> Self {
        Self {
            repo_map: 15,
            files: 60,
            diff: 15,
            commits: 4,
            ci: 3,
            issues: 3,
        }
    }
}

/// The token budget (T1): a total partitioned across the sections.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackBudget {
    /// The total token budget (the A1 default is 30 k).
    pub total_tokens: u32,
    /// The model family the estimate targets.
    pub family: ModelFamily,
    /// The per-section weights (percent).
    pub weights: SectionWeights,
}

impl Default for PackBudget {
    fn default() -> Self {
        Self {
            total_tokens: 30_000, // the A1 budget
            family: ModelFamily::Generic,
            weights: SectionWeights::default(),
        }
    }
}

impl PackBudget {
    /// This section's token budget; the six budgets partition
    /// [`PackBudget::total_tokens`] exactly (the rounding remainder rides
    /// the files section), so callers can sum them back to the total.
    #[must_use]
    pub fn section_tokens(&self, section: PackSection) -> u64 {
        let total = u64::from(self.total_tokens);
        let weighted = |weight: u8| total * u64::from(weight) / 100;
        let mut shares = [
            (PackSection::RepoMap, weighted(self.weights.repo_map)),
            (PackSection::Files, weighted(self.weights.files)),
            (PackSection::Diff, weighted(self.weights.diff)),
            (PackSection::Commits, weighted(self.weights.commits)),
            (PackSection::Ci, weighted(self.weights.ci)),
            (PackSection::Issues, weighted(self.weights.issues)),
        ];
        let assigned: u64 = shares.iter().map(|(_, tokens)| *tokens).sum();
        let remainder = total.saturating_sub(assigned);
        for (which, tokens) in &mut shares {
            if *which == PackSection::Files {
                *tokens += remainder;
            }
        }
        shares
            .iter()
            .find(|(which, _)| *which == section)
            .map_or(0, |(_, tokens)| *tokens)
    }
}

/// Hard limits the builder enforces before trusting the repo (INV-13).
#[derive(Debug, Clone)]
pub struct PackLimits {
    /// Walked entries before the scan stops (A1: a 100 k-file repo
    /// completes).
    pub max_walk_entries: usize,
    /// Maximum descent depth below the repo root.
    pub max_depth: usize,
    /// Included files (requested files always count first).
    pub max_files_included: usize,
    /// Read cap per file (the M83 inline-content parity).
    pub max_file_bytes: u64,
    /// Total content bytes the pack may inline.
    pub max_total_bytes: u64,
    /// Repo-map lines before the tree stops.
    pub max_repo_map_entries: usize,
    /// Repo-map text bytes.
    pub max_repo_map_bytes: u64,
    /// Files symbol-scanned for the repo map.
    pub max_symbol_files: usize,
    /// Symbols rendered per file.
    pub max_symbols_per_file: usize,
    /// Recent commit subjects.
    pub max_commits: usize,
    /// Bytes per provided text section (diff, one issue).
    pub max_section_bytes: u64,
}

impl Default for PackLimits {
    fn default() -> Self {
        Self {
            max_walk_entries: 100_000, // the A1 monorepo scale
            max_depth: 32,
            max_files_included: 256,
            max_file_bytes: 512 * 1024, // M83 MAX_INLINE_BYTES parity
            max_total_bytes: 8 * 1024 * 1024,
            max_repo_map_entries: 2_048,
            max_repo_map_bytes: 32 * 1024,
            max_symbol_files: 64,
            max_symbols_per_file: 32,
            max_commits: 20,
            max_section_bytes: 256 * 1024,
        }
    }
}

impl PackLimits {
    /// Tight caps for the test suites (fail fast, tiny memory).
    #[must_use]
    pub fn test_limits() -> Self {
        Self {
            max_walk_entries: 512,
            max_depth: 8,
            max_files_included: 16,
            max_file_bytes: 32 * 1024,
            max_total_bytes: 128 * 1024,
            max_repo_map_entries: 128,
            max_repo_map_bytes: 4 * 1024,
            max_symbol_files: 8,
            max_symbols_per_file: 8,
            max_commits: 5,
            max_section_bytes: 4 * 1024,
        }
    }
}

/// One explicitly requested file (T1: "selected files/ranges"; A1: the
/// requested files are included first).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackSelection {
    /// The repo-relative path.
    pub path: String,
    /// The 1-based first line (inclusive), when a range is requested.
    pub start_line: Option<u32>,
    /// The last line (inclusive), when a range is requested.
    pub end_line: Option<u32>,
    /// A per-file byte cap tighter than the global limit.
    pub max_bytes: Option<u64>,
}

impl PackSelection {
    /// A whole-file selection.
    #[must_use]
    pub fn file(path: String) -> Self {
        Self {
            path,
            start_line: None,
            end_line: None,
            max_bytes: None,
        }
    }

    /// A line-range selection (1-based, inclusive).
    #[must_use]
    pub fn lines(path: String, start_line: u32, end_line: u32) -> Self {
        Self {
            path,
            start_line: Some(start_line),
            end_line: Some(end_line),
            max_bytes: None,
        }
    }
}

/// One failing CI check (the M75 `BranchCi` projection — the daemon
/// adapts `BranchCi.failing_checks` onto this).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackCheck {
    /// The check name.
    pub name: String,
    /// The run URL.
    pub url: String,
}

/// The CI section payload (T1: "failing CI/test output").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackCi {
    /// The branch the checks ran on.
    pub branch: String,
    /// The CI state wire string (`braid_git::forge::CiState::as_str`).
    pub state: String,
    /// The failing checks, in provider order.
    pub failing_checks: Vec<PackCheck>,
}

/// The pack request (T1/T2/T3): what to assemble and under which rules.
#[derive(Debug, Clone)]
pub struct PackRequest {
    /// The repository root to scan.
    pub repo_root: PathBuf,
    /// The repository display name.
    pub repo_name: String,
    /// The output format (T3).
    pub format: PackFormat,
    /// The token budget (T1).
    pub budget: PackBudget,
    /// The explicitly requested files — included first (A1).
    pub selections: Vec<PackSelection>,
    /// Whether the repo map section renders.
    pub include_repo_map: bool,
    /// The provided diff text (T1: "current diff" — the M83 diff service
    /// renders it; the builder never shells out).
    pub include_diff: Option<String>,
    /// The CI section payload (T1: "failing CI/test output").
    pub include_ci: Option<PackCi>,
    /// The issue texts (T1: "issue text").
    pub include_issues: Vec<String>,
    /// How many recent commit subjects to include (T1: "recent commits";
    /// 0 skips the section).
    pub commit_count: usize,
    /// Additional ignore globs on top of `.gitignore`/`.braidignore`.
    pub extra_ignores: Vec<String>,
}

impl PackRequest {
    /// A default request for `repo_root`: Markdown, the A1 30 k budget,
    /// the repo map on, the ten most recent commits.
    #[must_use]
    pub fn new(repo_root: impl Into<PathBuf>, repo_name: impl Into<String>) -> Self {
        Self {
            repo_root: repo_root.into(),
            repo_name: repo_name.into(),
            format: PackFormat::Markdown,
            budget: PackBudget::default(),
            selections: Vec::new(),
            include_repo_map: true,
            include_diff: None,
            include_ci: None,
            include_issues: Vec::new(),
            commit_count: 10,
            extra_ignores: Vec::new(),
        }
    }
}

/// Why a file was included (A3: the manifest explains every inclusion).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InclusionKind {
    /// The caller requested it (A1: requested files come first).
    Requested,
    /// A repo-map key file (T1: "key files").
    KeyFile,
    /// Selected to fill the budget, alphabetically.
    Sampled,
}

impl InclusionKind {
    /// The stable wire string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Requested => "requested",
            Self::KeyFile => "key_file",
            Self::Sampled => "sampled",
        }
    }

    /// The human explanation the manifest renders.
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            Self::Requested => "requested by the caller",
            Self::KeyFile => "repo-map key file",
            Self::Sampled => "filler within the budget",
        }
    }
}

/// Why a file or section was excluded (A3: the manifest explains every
/// exclusion).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExclusionReason {
    /// An ignore rule matched (`pattern` is the rule text).
    Ignored {
        /// The matching rule text.
        pattern: String,
    },
    /// The M85 scanner flagged the content (A2: fail closed).
    SecretScrubbed {
        /// The scanner rule id.
        rule_id: String,
    },
    /// Binary content (NUL sniff) is never inlined.
    Binary,
    /// An LFS pointer (the payload is not local).
    LfsPointer,
    /// The file exceeds the byte cap.
    TooLarge {
        /// The file size in bytes.
        bytes: u64,
        /// The applied cap.
        cap: u64,
    },
    /// A requested file could not fit the files budget.
    BudgetExhausted,
    /// A symlink is never followed (INV-11).
    Symlink,
    /// The file could not be read.
    Unreadable,
    /// A path that is absolute or traverses outside the repo root.
    UnsafePath,
    /// A requested path that does not exist.
    MissingRequested {
        /// The bounded detail.
        detail: String,
    },
}

impl ExclusionReason {
    /// The stable wire string.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ignored { .. } => "ignored",
            Self::SecretScrubbed { .. } => "secret_scrubbed",
            Self::Binary => "binary",
            Self::LfsPointer => "lfs_pointer",
            Self::TooLarge { .. } => "too_large",
            Self::BudgetExhausted => "budget_exhausted",
            Self::Symlink => "symlink",
            Self::Unreadable => "unreadable",
            Self::UnsafePath => "unsafe_path",
            Self::MissingRequested { .. } => "missing",
        }
    }

    /// The bounded human detail the manifest renders.
    #[must_use]
    pub fn detail(&self) -> String {
        match self {
            Self::Ignored { pattern } => format!("pattern `{}`", bound(pattern, 80)),
            Self::SecretScrubbed { rule_id } => format!("rule {}", bound(rule_id, 60)),
            Self::Binary => "binary content".to_string(),
            Self::LfsPointer => "LFS pointer".to_string(),
            Self::TooLarge { bytes, cap } => format!("{bytes} bytes exceeds cap {cap}"),
            Self::BudgetExhausted => "does not fit the files budget".to_string(),
            Self::Symlink => "symlink not followed".to_string(),
            Self::Unreadable => "unreadable".to_string(),
            Self::UnsafePath => "outside the repo root".to_string(),
            Self::MissingRequested { detail } => bound(detail, 120),
        }
    }
}

/// One included file (A3: every inclusion explains itself).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackEntry {
    /// The repo-relative path.
    pub path: String,
    /// The included content bytes.
    pub bytes: u64,
    /// The estimated tokens of the included content.
    pub tokens: u64,
    /// Why it was included.
    pub kind: InclusionKind,
    /// The content was truncated to fit a cap or the budget.
    pub truncated: bool,
}

impl PackEntry {
    /// The human explanation the manifest renders.
    #[must_use]
    pub fn reason(&self) -> &'static str {
        self.kind.reason()
    }
}

/// One excluded file or section (A3: every exclusion names its reason).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackExclusion {
    /// The repo-relative path (or the section label, e.g. `diff`).
    pub path: String,
    /// Why it was excluded.
    pub reason: ExclusionReason,
}

/// One section's budget accounting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackSectionInfo {
    /// The section.
    pub section: PackSection,
    /// The estimated tokens of the rendered section.
    pub tokens: u64,
    /// The section's budget.
    pub budget_tokens: u64,
    /// The section content was truncated to fit the budget.
    pub truncated: bool,
}

/// The deterministic manifest (T2: "a manifest listing included/excluded
/// items and why"; T4: the provenance hash).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackManifest {
    /// The repository display name.
    pub repo: String,
    /// The output format.
    pub format: PackFormat,
    /// The total token budget.
    pub budget_tokens: u32,
    /// The estimated tokens of the pack content.
    pub estimated_tokens: u64,
    /// The per-section accounting.
    pub sections: Vec<PackSectionInfo>,
    /// The included files, in emission order (requested first, A1).
    pub included: Vec<PackEntry>,
    /// The excluded files/sections, sorted by path.
    pub excluded: Vec<PackExclusion>,
    /// Eligible files skipped only because the budget or the file cap
    /// ran out (explained by this aggregate; the manifest itself stays
    /// bounded — INV-13).
    pub budget_skipped: u64,
    /// The applied ignore rules (the policy behind the `ignored` rows).
    pub ignores: Vec<String>,
    /// Any limit was hit (INV-13).
    pub truncated: bool,
    /// The T4 provenance hash: SHA-256 of the pack content (all
    /// sections, manifest excluded) — reproducible.
    pub sha256: String,
}

impl PackManifest {
    /// The manifest as deterministic pretty JSON.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the manifest cannot serialize.
    pub fn to_json(&self) -> Result<Vec<u8>> {
        serde_json::to_vec_pretty(self).map_err(|err| anyhow::anyhow!("manifest serialize: {err}"))
    }

    /// Parses a manifest previously written by [`PackManifest::to_json`].
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the bytes are not a manifest.
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        serde_json::from_slice(bytes).map_err(|err| anyhow::anyhow!("manifest parse: {err}"))
    }
}

/// The built pack: the transport bytes and the manifest (T2/T3/T4).
#[derive(Debug, Clone)]
pub struct PackOutput {
    /// The transport bytes (Markdown, XML or the archive bundle).
    pub bytes: Vec<u8>,
    /// The manifest (also embedded in the output).
    pub manifest: PackManifest,
}

impl PackOutput {
    /// The T4 provenance hash (the manifest's content hash).
    #[must_use]
    pub fn sha256(&self) -> &str {
        &self.manifest.sha256
    }
}

/// The context-pack seam (T1–T4): one implementation per policy.
pub trait ContextPackBuilder: Send + Sync {
    /// Builds the pack for `request`.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the output cannot be rendered at all
    /// (archive serialization failures); per-file problems ride the
    /// manifest exclusions instead.
    fn build(&self, request: &PackRequest) -> Result<PackOutput>;
}

/// The default builder: bounded walk, budgeted sections, scanner-scrubbed
/// content, deterministic rendering (T1–T4).
#[derive(Clone)]
pub struct DefaultPackBuilder {
    limits: PackLimits,
    estimator: Option<Arc<dyn TokenEstimator>>,
    symbols: Arc<dyn SymbolExtractor>,
    secret_scanner: Option<Arc<dyn EntrySecretScanner>>,
}

impl DefaultPackBuilder {
    /// A builder with `limits`, the default heuristic estimator/symbols
    /// and no scanner attached.
    #[must_use]
    pub fn new(limits: PackLimits) -> Self {
        Self {
            limits,
            estimator: None,
            symbols: Arc::new(HeuristicSymbols),
            secret_scanner: None,
        }
    }

    /// Overrides the estimator (T1: configurable per model family; the
    /// default follows [`PackBudget::family`]).
    #[must_use]
    pub fn with_estimator(mut self, estimator: Arc<dyn TokenEstimator>) -> Self {
        self.estimator = Some(estimator);
        self
    }

    /// Overrides the symbol extractor (a tree-sitter-backed one replaces
    /// the heuristic scanner without touching callers).
    #[must_use]
    pub fn with_symbols(mut self, symbols: Arc<dyn SymbolExtractor>) -> Self {
        self.symbols = symbols;
        self
    }

    /// Attaches the M85 scanner adapter (T2: "secret scrubbing (M85)";
    /// the daemon wires `braid_git`'s scanner the same way it does for
    /// the M134 archive inspector).
    #[must_use]
    pub fn with_secret_scanner(mut self, scanner: Arc<dyn EntrySecretScanner>) -> Self {
        self.secret_scanner = Some(scanner);
        self
    }

    /// The estimator in effect for `request`.
    fn estimator_for(&self, request: &PackRequest) -> Arc<dyn TokenEstimator> {
        self.estimator
            .clone()
            .unwrap_or_else(|| Arc::new(HeuristicEstimator::for_family(request.budget.family)))
    }
}

/// One walked repo file (sorted by path before anything renders).
pub(crate) struct WalkedFile {
    /// The repo-relative path.
    pub(crate) rel: String,
    /// The file size in bytes.
    pub(crate) size: u64,
}

/// The walk caps (pack and snapshot share the walk; INV-13).
pub(crate) struct WalkCaps {
    /// Walked entries before the scan stops.
    pub(crate) max_entries: usize,
    /// Maximum descent depth below the repo root.
    pub(crate) max_depth: usize,
}

/// A compiled ignore rule (T2: `.gitignore` + `.braidignore` + extras).
pub(crate) struct IgnoreRule {
    pub(crate) source: String,
    pub(crate) pattern: Pattern,
}

/// Compiles the ignore rules; unparsable lines are skipped (the M66
/// discovery convention) — `.gitignore`, `.braidignore`, then extras.
pub(crate) fn compile_ignores(root: &Path, extra: &[String]) -> Vec<IgnoreRule> {
    let mut sources: Vec<String> = Vec::new();
    for name in [".gitignore", ".braidignore"] {
        let text = std::fs::read_to_string(root.join(name)).unwrap_or_default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            sources.push(line.to_string());
        }
    }
    sources.extend(extra.iter().cloned());
    sources
        .into_iter()
        .filter_map(|source| {
            Pattern::from_bytes_without_negation(source.as_bytes())
                .map(|pattern| IgnoreRule { source, pattern })
        })
        .collect()
}

/// True when `rule` matches the repo-relative path (a pattern without
/// `/` matches the basename at any depth, one with `/` the root-relative
/// path — the `gix::glob` semantics discovery uses).
pub(crate) fn rule_matches(rule: &IgnoreRule, rel: &str, is_dir: bool) -> bool {
    let rel_bstr = gix::bstr::BStr::new(rel.as_bytes());
    let basename_pos = rel.rfind('/').map(|pos| pos + 1);
    rule.pattern.matches_repo_relative_path(
        rel_bstr,
        basename_pos,
        Some(is_dir),
        Case::Sensitive,
        wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
    )
}

/// The first rule matching `rel`, checking the file itself and — for
/// gitignore directory semantics (`build/` ignores `build/out.bin`) —
/// its ancestor directories.
pub(crate) fn matching_rule<'a>(
    rel: &str,
    is_dir: bool,
    rules: &'a [IgnoreRule],
) -> Option<&'a IgnoreRule> {
    rules.iter().find(|rule| {
        rule_matches(rule, rel, is_dir) || (!is_dir && ancestor_dir_matches(rule, rel))
    })
}

/// True when the rule matches one of the file's ancestor directories.
fn ancestor_dir_matches(rule: &IgnoreRule, rel: &str) -> bool {
    let mut checked = String::new();
    for segment in rel.split('/') {
        if !checked.is_empty() {
            checked.push('/');
        }
        checked.push_str(segment);
        let is_dir = true;
        if rule_matches(rule, &checked, is_dir) {
            return true;
        }
    }
    false
}

/// Bounds a string to `max` chars on char boundaries (INV-13).
pub(crate) fn bound(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// Truncates `text` to at most `cap` bytes on a line boundary; returns
/// the fitted text and whether anything was cut.
fn truncate_bytes(text: &str, cap: u64) -> (String, bool) {
    if text.len() as u64 <= cap {
        return (text.to_string(), false);
    }
    let cap = usize::try_from(cap).unwrap_or(usize::MAX);
    let mut cut = 0_usize;
    for (index, line) in text.lines().enumerate() {
        let line_len = line.len() + 1;
        if cut + line_len > cap {
            return (bound(text, cut), index > 0);
        }
        cut += line_len;
    }
    (bound(text, cut), true)
}

/// Truncates `text` to at most `budget` estimated tokens on a line
/// boundary; returns the fitted text, whether it was truncated and its
/// token estimate (empty text when even the first line does not fit).
fn fit_to_budget(text: &str, budget: u64, estimator: &dyn TokenEstimator) -> (String, bool, u64) {
    let total = estimator.estimate_tokens(text);
    if total <= budget {
        return (text.to_string(), false, total);
    }
    let mut fitted = String::new();
    let mut tokens = 0_u64;
    for line in text.lines() {
        let line_tokens = estimator.estimate_tokens(line);
        if tokens + line_tokens > budget {
            if fitted.is_empty() {
                return (String::new(), true, 0);
            }
            return (fitted, true, tokens.max(1));
        }
        fitted.push_str(line);
        fitted.push('\n');
        tokens += line_tokens;
    }
    (fitted, true, tokens.max(1))
}

/// Sniffs binary content (a NUL byte in the head; INV-11: never inline).
pub(crate) fn is_binary(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(SNIFF_BYTES)];
    head.contains(&0)
}

/// Sniffs an LFS pointer (T2: LFS exclusion).
pub(crate) fn is_lfs_pointer(bytes: &[u8]) -> bool {
    bytes
        .get(..LFS_POINTER_PREFIX.len())
        .is_some_and(|head| head == LFS_POINTER_PREFIX.as_bytes())
}

/// Reads up to `cap` bytes of a file (bounded; INV-13).
pub(crate) fn read_capped(path: &Path, cap: u64) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let reserve = usize::try_from(cap).unwrap_or(usize::MAX);
    let mut buf = Vec::with_capacity(reserve.min(64 * 1024));
    file.take(cap).read_to_end(&mut buf)?;
    Ok(buf)
}

/// True when the path is a repo-map key file (T1).
fn is_key_file(rel: &str) -> bool {
    let basename = rel.rsplit('/').next().unwrap_or(rel);
    KEY_FILE_NAMES.contains(&basename.to_lowercase().as_str())
}

/// The sort rank putting key files ahead of the alphabetical fill.
fn key_rank(rel: &str) -> u8 {
    u8::from(!is_key_file(rel))
}

/// Applies the requested line range (1-based, inclusive) to the text.
fn apply_line_range(text: &str, selection: &PackSelection) -> String {
    let (Some(start), Some(end)) = (selection.start_line, selection.end_line) else {
        return text.to_string();
    };
    let mut out = String::new();
    for (index, line) in text.lines().enumerate() {
        let line_no = u32::try_from(index + 1).unwrap_or(u32::MAX);
        if line_no >= start && line_no <= end {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// The scanner outcome for one text candidate.
enum Scrub {
    /// Clean.
    Clean,
    /// At least one rule flagged the text (A2: fail closed).
    Flagged(String),
}

/// Scans text through the attached hook (A2).
fn scrub(builder: &DefaultPackBuilder, name: &str, text: &str) -> Scrub {
    let Some(scanner) = &builder.secret_scanner else {
        return Scrub::Clean;
    };
    let hints: Vec<SecretHint> = scanner.scan_entry(name, text).into_iter().take(8).collect();
    hints
        .first()
        .map_or(Scrub::Clean, |hint| Scrub::Flagged(hint.rule_id.clone()))
}

/// The per-build accounting (INV-13: every list bounded).
struct BuildState {
    entries: Vec<PackEntry>,
    exclusions: Vec<PackExclusion>,
    truncated: bool,
}

impl BuildState {
    /// Records an exclusion until the row cap; past the cap the manifest
    /// just reports truncated (INV-13).
    fn exclude(&mut self, path: &str, reason: ExclusionReason) {
        if self.exclusions.len() < MAX_EXCLUSION_ROWS {
            self.exclusions.push(PackExclusion {
                path: path.to_string(),
                reason,
            });
        } else {
            self.truncated = true;
        }
    }
}

/// One rendered file: the manifest entry plus its fitted content (the
/// content rides the output, the entry rides the manifest).
#[derive(Debug, Clone)]
struct BuiltFile {
    entry: PackEntry,
    content: String,
}

/// The rendered sections ready for the formatters.
#[derive(Debug, Clone)]
struct RenderedSections {
    repo_map: Option<String>,
    files: Vec<BuiltFile>,
    diff: Option<String>,
    commits: Option<Vec<String>>,
    ci: Option<String>,
    issues: Option<Vec<(String, String)>>,
}

/// Walks the repo (bounded, deterministic): files sorted by path,
/// ignored directories skipped with one manifest row, `.git` skipped
/// silently, symlinks excluded. Shared by the M145 pack builder and the
/// M147 snapshot exporter.
pub(crate) fn walk_repo(
    root: &Path,
    rules: &[IgnoreRule],
    caps: &WalkCaps,
) -> (Vec<WalkedFile>, Vec<PackExclusion>, bool) {
    let mut files = Vec::new();
    let mut exclusions = Vec::new();
    let mut truncated = false;
    let mut stack = vec![(PathBuf::from(root), String::new(), 0_usize)];
    while let Some((dir, rel_prefix, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            if !rel_prefix.is_empty() {
                exclusions.push(PackExclusion {
                    path: rel_prefix,
                    reason: ExclusionReason::Unreadable,
                });
            }
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = if rel_prefix.is_empty() {
                name.clone()
            } else {
                format!("{rel_prefix}/{name}")
            };
            if file_type.is_dir() {
                if name == ".git" {
                    continue;
                }
                if let Some(rule) = matching_rule(&rel, true, rules) {
                    if exclusions.len() < MAX_EXCLUSION_ROWS {
                        exclusions.push(PackExclusion {
                            path: format!("{rel}/"),
                            reason: ExclusionReason::Ignored {
                                pattern: rule.source.clone(),
                            },
                        });
                    } else {
                        truncated = true;
                    }
                    continue;
                }
                if depth + 1 > caps.max_depth {
                    truncated = true;
                    continue;
                }
                stack.push((entry.path(), rel, depth + 1));
                continue;
            }
            if files.len() >= caps.max_entries {
                truncated = true;
                break;
            }
            if file_type.is_symlink() {
                if exclusions.len() < MAX_EXCLUSION_ROWS {
                    exclusions.push(PackExclusion {
                        path: rel,
                        reason: ExclusionReason::Symlink,
                    });
                } else {
                    truncated = true;
                }
                continue;
            }
            // Leaf ignore rules (`*.log`) record one row per file so the
            // manifest explains every skip (A3); subtree rules already
            // stopped the descent above.
            if let Some(rule) = matching_rule(&rel, false, rules) {
                if exclusions.len() < MAX_EXCLUSION_ROWS {
                    exclusions.push(PackExclusion {
                        path: rel,
                        reason: ExclusionReason::Ignored {
                            pattern: rule.source.clone(),
                        },
                    });
                } else {
                    truncated = true;
                }
                continue;
            }
            let size = entry.metadata().map_or(0, |meta| meta.len());
            files.push(WalkedFile { rel, size });
        }
    }
    files.sort_unstable_by(|a, b| a.rel.cmp(&b.rel));
    (files, exclusions, truncated)
}

/// Reads the recent commit subjects from `HEAD` (the gix rev-walk the
/// M84 draft seam uses; a non-repo or empty history means no section —
/// packing a plain folder is legitimate).
fn commit_subjects(root: &Path, count: usize) -> Vec<String> {
    let Ok(repo) = gix::open(root) else {
        return Vec::new();
    };
    let Ok(head) = repo.head_id() else {
        return Vec::new();
    };
    let Ok(walk) = repo.rev_walk([head]).all() else {
        return Vec::new();
    };
    let mut subjects = Vec::new();
    for info in walk.flatten().take(count) {
        if let Ok(commit) = repo
            .find_object(info.id)
            .and_then(gix::Object::try_into_commit)
            && let Ok(message) = commit.message()
        {
            let summary = message.summary().to_string();
            if !summary.is_empty() {
                let short = bound(&info.id.to_string(), SHORT_ID_CHARS);
                subjects.push(format!("{short} {summary}"));
            }
        }
    }
    subjects
}

/// Renders the CI section text (T1).
fn render_ci(ci: &PackCi) -> String {
    let mut text = format!(
        "branch: {} — {}\n",
        bound(&ci.branch, 120),
        bound(&ci.state, 40)
    );
    for check in ci.failing_checks.iter().take(64) {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(
            text,
            "- {} ({})",
            bound(&check.name, 120),
            bound(&check.url, 200)
        );
    }
    text
}

/// Renders the repo map (T1: tree + key files + symbols; key files
/// marked, symbol files bounded, the block capped).
fn render_repo_map(
    builder: &DefaultPackBuilder,
    request: &PackRequest,
    walked: &[WalkedFile],
    rules: &[IgnoreRule],
) -> String {
    let limits = &builder.limits;
    let mut lines: Vec<String> = Vec::new();
    for file in walked.iter().take(limits.max_repo_map_entries) {
        if matching_rule(&file.rel, false, rules).is_some() {
            continue;
        }
        let marker = if is_key_file(&file.rel) { "* " } else { "" };
        lines.push(format!("{marker}{}", file.rel));
    }
    if walked.len() > limits.max_repo_map_entries {
        lines.push(format!(
            "… (+{} more files)",
            walked.len() - limits.max_repo_map_entries
        ));
    }
    // Symbols for up to max_symbol_files source files, key files first.
    let mut symbol_files = 0_usize;
    for file in walked {
        if symbol_files >= limits.max_symbol_files {
            break;
        }
        let lower = file.rel.to_lowercase();
        let ext = lower.rsplit('.').next().unwrap_or("");
        if !SYMBOL_EXTS.contains(&ext) || file.size > SYMBOL_READ_BYTES {
            continue;
        }
        let Ok(bytes) = read_capped(&request.repo_root.join(&file.rel), SYMBOL_READ_BYTES) else {
            continue;
        };
        if is_binary(&bytes) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let symbols = builder
            .symbols
            .extract(&file.rel, &text)
            .into_iter()
            .take(limits.max_symbols_per_file)
            .collect::<Vec<_>>();
        if symbols.is_empty() {
            continue;
        }
        symbol_files += 1;
        let rendered = symbols
            .iter()
            .map(|symbol| {
                format!(
                    "{} {} (L{})",
                    symbol.kind.as_str(),
                    symbol.name,
                    symbol.line
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("{}: {}", file.rel, rendered));
    }
    let mut text = lines.join("\n");
    text.push('\n');
    let (capped, _) = truncate_bytes(&text, limits.max_repo_map_bytes);
    capped
}

/// XML-escapes text content (structured XML never embeds raw bytes).
fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

// The context-pack seam: the default budgeted, deterministic builder.
impl ContextPackBuilder for DefaultPackBuilder {
    fn build(&self, request: &PackRequest) -> Result<PackOutput> {
        let estimator = self.estimator_for(request);
        let rules = compile_ignores(&request.repo_root, &request.extra_ignores);
        let (walked, walk_exclusions, walk_truncated) = walk_repo(
            &request.repo_root,
            &rules,
            &WalkCaps {
                max_entries: self.limits.max_walk_entries,
                max_depth: self.limits.max_depth,
            },
        );

        let mut state = BuildState {
            entries: Vec::new(),
            exclusions: walk_exclusions,
            truncated: walk_truncated,
        };
        let mut built: Vec<BuiltFile> = Vec::new();
        let mut included_paths: BTreeSet<String> = BTreeSet::new();
        let files_budget = request.budget.section_tokens(PackSection::Files);

        // Requested files first (A1), in request order; explicit
        // selection overrides the ignore rules (git semantics), never
        // the secret scrub (A2).
        for selection in &request.selections {
            let rel = selection.path.clone();
            // A repeated selection never duplicates the entry (the first
            // occurrence wins; the manifest stays unique by path).
            if included_paths.contains(&rel) {
                continue;
            }
            let disk_path = request.repo_root.join(&rel);
            let Ok(meta) = std::fs::symlink_metadata(&disk_path) else {
                state.exclude(
                    &rel,
                    ExclusionReason::MissingRequested {
                        detail: "not found under the repo root".to_string(),
                    },
                );
                continue;
            };
            if meta.file_type().is_symlink() {
                state.exclude(&rel, ExclusionReason::Symlink);
                continue;
            }
            let size = meta.len();
            let cap = selection
                .max_bytes
                .unwrap_or(self.limits.max_file_bytes)
                .min(self.limits.max_file_bytes);
            if size > cap {
                state.exclude(&rel, ExclusionReason::TooLarge { bytes: size, cap });
                continue;
            }
            let Ok(bytes) = read_capped(&disk_path, cap) else {
                state.exclude(&rel, ExclusionReason::Unreadable);
                continue;
            };
            if is_binary(&bytes) {
                state.exclude(&rel, ExclusionReason::Binary);
                continue;
            }
            if is_lfs_pointer(&bytes) {
                state.exclude(&rel, ExclusionReason::LfsPointer);
                continue;
            }
            let raw = String::from_utf8_lossy(&bytes).into_owned();
            let text = apply_line_range(&raw, selection);
            let used: u64 = state.entries.iter().map(|entry| entry.tokens).sum();
            let remaining = files_budget.saturating_sub(used);
            let (fitted, truncated, tokens) = fit_to_budget(&text, remaining, &*estimator);
            // Only a genuine "nothing fits" excludes; an empty file is a
            // legitimate zero-token inclusion.
            if fitted.is_empty() && truncated {
                state.exclude(&rel, ExclusionReason::BudgetExhausted);
                continue;
            }
            if let Scrub::Flagged(rule_id) = scrub(self, &rel, &fitted) {
                state.exclude(&rel, ExclusionReason::SecretScrubbed { rule_id });
                continue;
            }
            state.truncated |= truncated;
            included_paths.insert(rel.clone());
            state.entries.push(PackEntry {
                path: rel.clone(),
                bytes: fitted.len() as u64,
                tokens,
                kind: InclusionKind::Requested,
                truncated,
            });
            built.push(BuiltFile {
                entry: state.entries[state.entries.len() - 1].clone(),
                content: fitted,
            });
        }

        // Fill the remaining files budget: key files first, then
        // alphabetical (deterministic; the aggregate carries the rest).
        let mut used: u64 = state.entries.iter().map(|entry| entry.tokens).sum();
        let mut candidates: Vec<&WalkedFile> = walked
            .iter()
            .filter(|file| {
                !included_paths.contains(&file.rel)
                    && matching_rule(&file.rel, false, &rules).is_none()
            })
            .collect();
        candidates.sort_unstable_by(|a, b| {
            key_rank(&a.rel)
                .cmp(&key_rank(&b.rel))
                .then_with(|| a.rel.cmp(&b.rel))
        });
        let mut skipped_budget: u64 = 0;
        for candidate in candidates {
            let files_capped = state.entries.len() >= self.limits.max_files_included;
            let bytes_capped = state.entries.iter().map(|entry| entry.bytes).sum::<u64>()
                >= self.limits.max_total_bytes;
            if files_capped || bytes_capped || used >= files_budget {
                skipped_budget += 1;
                continue;
            }
            if candidate.size > self.limits.max_file_bytes {
                state.exclude(
                    &candidate.rel,
                    ExclusionReason::TooLarge {
                        bytes: candidate.size,
                        cap: self.limits.max_file_bytes,
                    },
                );
                continue;
            }
            let Ok(bytes) = read_capped(
                &request.repo_root.join(&candidate.rel),
                self.limits.max_file_bytes,
            ) else {
                state.exclude(&candidate.rel, ExclusionReason::Unreadable);
                continue;
            };
            if is_binary(&bytes) {
                state.exclude(&candidate.rel, ExclusionReason::Binary);
                continue;
            }
            if is_lfs_pointer(&bytes) {
                state.exclude(&candidate.rel, ExclusionReason::LfsPointer);
                continue;
            }
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let remaining = files_budget.saturating_sub(used);
            let (fitted, truncated, tokens) = fit_to_budget(&text, remaining, &*estimator);
            if fitted.is_empty() && truncated {
                skipped_budget += 1;
                continue;
            }
            if let Scrub::Flagged(rule_id) = scrub(self, &candidate.rel, &fitted) {
                state.exclude(&candidate.rel, ExclusionReason::SecretScrubbed { rule_id });
                continue;
            }
            used = used.saturating_add(tokens);
            state.truncated |= truncated;
            included_paths.insert(candidate.rel.clone());
            let kind = if is_key_file(&candidate.rel) {
                InclusionKind::KeyFile
            } else {
                InclusionKind::Sampled
            };
            state.entries.push(PackEntry {
                path: candidate.rel.clone(),
                bytes: fitted.len() as u64,
                tokens,
                kind,
                truncated,
            });
            let entry = state.entries[state.entries.len() - 1].clone();
            built.push(BuiltFile {
                entry,
                content: fitted,
            });
        }
        let files_used: u64 = state.entries.iter().map(|entry| entry.tokens).sum();
        state.truncated |= skipped_budget > 0;

        // The provided text sections (T1): budgeted, bounded, scrubbed
        // (A2: fail closed). Each renders from raw data; the formatters
        // pick the shapes they need.
        let diff_text = request.include_diff.as_ref().and_then(|diff| {
            let budget = request.budget.section_tokens(PackSection::Diff);
            if budget == 0 {
                return None;
            }
            if let Scrub::Flagged(rule_id) = scrub(self, "diff", diff) {
                state.exclude("diff", ExclusionReason::SecretScrubbed { rule_id });
                return None;
            }
            let (capped, capped_now) = truncate_bytes(diff, self.limits.max_section_bytes);
            let (fitted, truncated, tokens) = fit_to_budget(&capped, budget, &*estimator);
            if fitted.is_empty() {
                return None;
            }
            state.truncated |= truncated || capped_now;
            Some((fitted, tokens, truncated || capped_now))
        });
        let commits_text = if request.commit_count > 0 {
            let subjects = commit_subjects(
                &request.repo_root,
                request.commit_count.min(self.limits.max_commits),
            );
            if subjects.is_empty() {
                None
            } else {
                let joined = subjects
                    .iter()
                    .map(|subject| format!("- {subject}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let budget = request.budget.section_tokens(PackSection::Commits);
                let (fitted, truncated, tokens) = fit_to_budget(&joined, budget, &*estimator);
                if fitted.is_empty() {
                    None
                } else {
                    state.truncated |= truncated;
                    Some((fitted, tokens, truncated))
                }
            }
        } else {
            None
        };
        let ci_text = request.include_ci.as_ref().map(|ci| {
            let text = render_ci(ci);
            let budget = request.budget.section_tokens(PackSection::Ci);
            let (fitted, truncated, tokens) = fit_to_budget(&text, budget, &*estimator);
            state.truncated |= truncated;
            (fitted, tokens, truncated)
        });
        let mut issue_parts: Vec<(String, String)> = Vec::new();
        for (index, issue) in request.include_issues.iter().enumerate() {
            let label = format!("issues[{index}]");
            let (capped, _) = truncate_bytes(issue, self.limits.max_section_bytes);
            let budget = request.budget.section_tokens(PackSection::Issues);
            if budget == 0 {
                break;
            }
            if let Scrub::Flagged(rule_id) = scrub(self, &label, &capped) {
                state.exclude(&label, ExclusionReason::SecretScrubbed { rule_id });
                continue;
            }
            let (fitted, truncated, _) = fit_to_budget(&capped, budget, &*estimator);
            if fitted.is_empty() {
                continue;
            }
            state.truncated |= truncated;
            issue_parts.push((label, fitted));
        }

        // The repo map (T1).
        let repo_map_text = if request.include_repo_map {
            let map = render_repo_map(self, request, &walked, &rules);
            let budget = request.budget.section_tokens(PackSection::RepoMap);
            let (fitted, truncated, tokens) = fit_to_budget(&map, budget, &*estimator);
            state.truncated |= truncated;
            Some((fitted, tokens, truncated))
        } else {
            None
        };

        // The section accounting (fixed order; present sections only).
        let mut sections = Vec::new();
        if let Some((_, tokens, truncated)) = &repo_map_text {
            sections.push(PackSectionInfo {
                section: PackSection::RepoMap,
                tokens: *tokens,
                budget_tokens: request.budget.section_tokens(PackSection::RepoMap),
                truncated: *truncated,
            });
        }
        sections.push(PackSectionInfo {
            section: PackSection::Files,
            tokens: files_used,
            budget_tokens: files_budget,
            truncated: skipped_budget > 0,
        });
        if let Some((_, tokens, truncated)) = &diff_text {
            sections.push(PackSectionInfo {
                section: PackSection::Diff,
                tokens: *tokens,
                budget_tokens: request.budget.section_tokens(PackSection::Diff),
                truncated: *truncated,
            });
        }
        if let Some((_, tokens, truncated)) = &commits_text {
            sections.push(PackSectionInfo {
                section: PackSection::Commits,
                tokens: *tokens,
                budget_tokens: request.budget.section_tokens(PackSection::Commits),
                truncated: *truncated,
            });
        }
        if let Some((_, tokens, truncated)) = &ci_text {
            sections.push(PackSectionInfo {
                section: PackSection::Ci,
                tokens: *tokens,
                budget_tokens: request.budget.section_tokens(PackSection::Ci),
                truncated: *truncated,
            });
        }
        if !issue_parts.is_empty() {
            let tokens: u64 = issue_parts
                .iter()
                .map(|(_, text)| estimator.estimate_tokens(text))
                .sum();
            sections.push(PackSectionInfo {
                section: PackSection::Issues,
                tokens,
                budget_tokens: request.budget.section_tokens(PackSection::Issues),
                truncated: false,
            });
        }

        state.exclusions.sort_by(|a, b| a.path.cmp(&b.path));
        let mut ignores: Vec<String> = rules.iter().map(|rule| rule.source.clone()).collect();
        ignores.sort();
        ignores.dedup();
        let estimated_tokens: u64 = sections.iter().map(|section| section.tokens).sum();
        let rendered = RenderedSections {
            repo_map: repo_map_text.map(|(text, _, _)| text),
            files: built,
            diff: diff_text.map(|(text, _, _)| text),
            commits: commits_text.map(|(text, _, _)| {
                text.lines()
                    .map(|line| line.trim_start_matches("- ").to_string())
                    .collect()
            }),
            ci: ci_text.map(|(text, _, _)| text),
            issues: if issue_parts.is_empty() {
                None
            } else {
                Some(issue_parts)
            },
        };
        let manifest = PackManifest {
            repo: request.repo_name.clone(),
            format: request.format,
            budget_tokens: request.budget.total_tokens,
            estimated_tokens,
            sections,
            included: state.entries.clone(),
            excluded: state.exclusions.clone(),
            budget_skipped: skipped_budget,
            ignores,
            truncated: state.truncated,
            sha256: String::new(),
        };
        // The content hash (T4) covers every section, manifest excluded,
        // so embedding the manifest cannot make the hash circular.
        let content = render_content(request, &rendered);
        let sha256 = hash_hex(content.as_bytes());
        let manifest = PackManifest { sha256, ..manifest };
        let bytes = match request.format {
            PackFormat::Markdown => {
                let mut full = content.clone();
                full.push_str(&render_manifest_markdown(&manifest));
                full.into_bytes()
            }
            PackFormat::Xml => {
                let mut full = content.clone();
                full.push_str(&render_manifest_xml(&manifest));
                full.into_bytes()
            }
            PackFormat::Archive => {
                let mut md = content.clone();
                md.push_str(&render_manifest_markdown(&manifest));
                build_archive(&md, &manifest, &rendered)?
            }
        };
        Ok(PackOutput { bytes, manifest })
    }
}

/// Renders the pack content — every section, manifest excluded — in the
/// request's format (deterministic: input order only). Markdown and the
/// archive bundle share the Markdown content; XML is structured.
fn render_content(request: &PackRequest, sections: &RenderedSections) -> String {
    match request.format {
        PackFormat::Markdown | PackFormat::Archive => render_markdown(request, sections),
        PackFormat::Xml => render_xml(request, sections),
    }
}

/// The Markdown rendering (T3, the default).
fn render_markdown(request: &PackRequest, sections: &RenderedSections) -> String {
    let mut out = String::new();
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(out, "# Context pack — {}", bound(&request.repo_name, 120));
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(
        out,
        "Budget: {} tokens; format: markdown.\n",
        request.budget.total_tokens
    );
    if let Some(map) = &sections.repo_map {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "## Repository map\n");
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "{map}");
    }
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(out, "## Files\n");
    if sections.files.is_empty() {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "(no files fit the budget)\n");
    }
    for file in &sections.files {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(
            out,
            "### {} ({}; {} bytes; {} tokens{})",
            file.entry.path,
            file.entry.kind.reason(),
            file.entry.bytes,
            file.entry.tokens,
            if file.entry.truncated {
                "; truncated"
            } else {
                ""
            }
        );
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "~~~~");
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "{}", file.content);
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "~~~~\n");
    }
    if let Some(diff) = &sections.diff {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "## Diff\n");
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "~~~~");
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "{diff}");
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "~~~~\n");
    }
    if let Some(commits) = &sections.commits {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "## Recent commits\n");
        for subject in commits {
            // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
            let _ = writeln!(out, "- {subject}");
        }
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out);
    }
    if let Some(ci) = &sections.ci {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "## CI\n");
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "{ci}");
    }
    if let Some(issues) = &sections.issues {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "## Issues\n");
        for (label, text) in issues {
            // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
            let _ = writeln!(out, "### {label}\n{text}");
        }
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out);
    }
    out
}

/// The XML rendering (T3): structured, escaped elements.
fn render_xml(request: &PackRequest, sections: &RenderedSections) -> String {
    let mut out = String::new();
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(
        out,
        "<context-pack repo=\"{}\" budget_tokens=\"{}\" format=\"xml\">",
        escape_xml(&bound(&request.repo_name, 120)),
        request.budget.total_tokens
    );
    if let Some(map) = &sections.repo_map {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "  <repo-map>\n{}\n  </repo-map>", escape_xml(map));
    }
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(out, "  <files>");
    for file in &sections.files {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(
            out,
            "    <file path=\"{}\" bytes=\"{}\" tokens=\"{}\" kind=\"{}\" truncated=\"{}\">",
            escape_xml(&file.entry.path),
            file.entry.bytes,
            file.entry.tokens,
            file.entry.kind.as_str(),
            file.entry.truncated
        );
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "{}", escape_xml(&file.content));
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "    </file>");
    }
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(out, "  </files>");
    if let Some(diff) = &sections.diff {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "  <diff>\n{}\n  </diff>", escape_xml(diff));
    }
    if let Some(commits) = &sections.commits {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "  <commits>");
        for subject in commits {
            // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
            let _ = writeln!(out, "    <commit>{}</commit>", escape_xml(subject));
        }
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "  </commits>");
    }
    if let Some(ci) = &sections.ci {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "  <ci>\n{}\n  </ci>", escape_xml(ci));
    }
    if let Some(issues) = &sections.issues {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "  <issues>");
        for (label, text) in issues {
            // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
            let _ = writeln!(
                out,
                "    <issue label=\"{}\">\n{}\n    </issue>",
                escape_xml(label),
                escape_xml(text)
            );
        }
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "  </issues>");
    }
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(out, "</context-pack>");
    out
}

/// The manifest appendix in Markdown (A3: rendered into the pack).
fn render_manifest_markdown(manifest: &PackManifest) -> String {
    let mut out = String::new();
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(
        out,
        "## Manifest\n\nrepo: {}; format: {}; budget: {} tokens; estimated: {}; sha256: {}{}\n",
        manifest.repo,
        manifest.format.as_str(),
        manifest.budget_tokens,
        manifest.estimated_tokens,
        manifest.sha256,
        if manifest.truncated {
            "; truncated"
        } else {
            ""
        }
    );
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(out, "### Included\n");
    for entry in &manifest.included {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(
            out,
            "- `{}` — {} ({} bytes, {} tokens{})",
            entry.path,
            entry.reason(),
            entry.bytes,
            entry.tokens,
            if entry.truncated { ", truncated" } else { "" }
        );
    }
    if manifest.included.is_empty() {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "- (none)\n");
    }
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(out, "\n### Excluded\n");
    for exclusion in &manifest.excluded {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(
            out,
            "- `{}` — {} ({})",
            exclusion.path,
            exclusion.reason.as_str(),
            exclusion.reason.detail()
        );
    }
    if manifest.excluded.is_empty() {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "- (none)");
    }
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(
        out,
        "\n### Budget\n\n- {} eligible file(s) skipped: budget exhausted\n",
        manifest.budget_skipped
    );
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(out, "### Ignore rules\n");
    for rule in &manifest.ignores {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "- `{}`", bound(rule, 80));
    }
    if manifest.ignores.is_empty() {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(out, "- (none)");
    }
    out
}

/// The manifest appendix in XML (A3).
fn render_manifest_xml(manifest: &PackManifest) -> String {
    let mut out = String::new();
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(
        out,
        "<manifest repo=\"{}\" format=\"{}\" budget_tokens=\"{}\" estimated_tokens=\"{}\" sha256=\"{}\" truncated=\"{}\">",
        escape_xml(&manifest.repo),
        manifest.format.as_str(),
        manifest.budget_tokens,
        manifest.estimated_tokens,
        manifest.sha256,
        manifest.truncated
    );
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(out, "  <included>");
    for entry in &manifest.included {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(
            out,
            "    <entry path=\"{}\" kind=\"{}\" bytes=\"{}\" tokens=\"{}\" truncated=\"{}\"/>",
            escape_xml(&entry.path),
            entry.kind.as_str(),
            entry.bytes,
            entry.tokens,
            entry.truncated
        );
    }
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(out, "  </included>");
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(out, "  <excluded>");
    for exclusion in &manifest.excluded {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = writeln!(
            out,
            "    <entry path=\"{}\" reason=\"{}\" detail=\"{}\"/>",
            escape_xml(&exclusion.path),
            exclusion.reason.as_str(),
            escape_xml(&exclusion.reason.detail())
        );
    }
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(out, "  </excluded>");
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = writeln!(
        out,
        "  <budget skipped=\"{}\"/>\n</manifest>",
        manifest.budget_skipped
    );
    out
}

/// Builds the archive bundle (T3): PACK.md + manifest.json + the included
/// files, entries sorted, fixed timestamps — deterministic bytes.
///
/// # Errors
///
/// [`anyhow::Error`] when the zip writer fails (out-of-memory disks and
/// the like).
fn build_archive(
    pack_md: &str,
    manifest: &PackManifest,
    sections: &RenderedSections,
) -> Result<Vec<u8>> {
    let cursor = std::io::Cursor::new(Vec::new());
    let mut writer = zip::ZipWriter::new(cursor);
    let options = archive_options();
    writer
        .start_file("PACK.md", options)
        .map_err(|err| anyhow::anyhow!("archive PACK.md: {err}"))?;
    std::io::Write::write_all(&mut writer, pack_md.as_bytes())
        .map_err(|err| anyhow::anyhow!("archive PACK.md write: {err}"))?;
    writer
        .start_file("manifest.json", options)
        .map_err(|err| anyhow::anyhow!("archive manifest: {err}"))?;
    let manifest_json = manifest.to_json()?;
    std::io::Write::write_all(&mut writer, &manifest_json)
        .map_err(|err| anyhow::anyhow!("archive manifest write: {err}"))?;
    let mut files = sections.files.clone();
    files.sort_by(|a, b| a.entry.path.cmp(&b.entry.path));
    for file in &files {
        let name = format!("files/{}", file.entry.path);
        writer
            .start_file(name.clone(), options)
            .map_err(|err| anyhow::anyhow!("archive {name}: {err}"))?;
        std::io::Write::write_all(&mut writer, file.content.as_bytes())
            .map_err(|err| anyhow::anyhow!("archive {name} write: {err}"))?;
    }
    let cursor = writer
        .finish()
        .map_err(|err| anyhow::anyhow!("archive finish: {err}"))?;
    Ok(cursor.into_inner())
}

/// The fixed archive entry options (1980-01-01, unix 0644, deflate):
/// byte-reproducible output (T4).
fn archive_options() -> zip::write::SimpleFileOptions {
    let date = zip::DateTime::from_date_and_time(1980, 1, 1, 0, 0, 0).unwrap_or_default();
    zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o644)
        .last_modified_time(date)
}
