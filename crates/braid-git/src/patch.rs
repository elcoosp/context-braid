//! The M141 patch seam (`docs/milestones/M141.md`): apply unified diffs,
//! git patches, SEARCH/REPLACE blocks and path-annotated code fences from
//! agent responses, with fuzzy hunk placement, confidence scoring and
//! dry-run parity — on top of the M140 apply pipeline.
//!
//! > **T1.** Parsers for unified diff, git patch, SEARCH/REPLACE blocks,
//! > and path-annotated code fences (several vendor conventions) with
//! > confidence scoring.
//! > **T2.** Fuzzy hunk placement (context drift tolerance), whitespace
//! > policy, detection of ambiguous matches, dry-run preview with
//! > per-hunk accept/reject.
//! > **T3.** Safety: file path normalization, restrict to repo, refuse
//! > sensitive paths unless confirmed.
//! > **A1.** On a corpus of ≥ 200 real-world responses, ≥ 90 % apply
//! > cleanly or produce precise conflict reports; zero writes outside
//! > the repo.
//! > **A2.** Dry-run output matches final result exactly (test).
//!
//! Design (why this shape):
//!
//! - **One computation, two surfaces (A2).** The dry run and the real
//!   apply share the exact placement code: the planned files are
//!   computed against the *base revision* (`git show base:path`) either
//!   way — the dry run simply stops before the M140 pipeline writes.
//!   The preview is therefore byte-exact, not approximate.
//! - **The pipeline stays pure git.** [`apply_patch`] computes the
//!   overlay and hands it to [`crate::apply::apply_artifact`] (T3
//!   resumable: the same `(session, short)` reuses the worktree/branch,
//!   and an identical re-apply produces no new commit).
//! - **Honest placement (INV-15).** A hunk that cannot be placed
//!   deterministically is a per-file `Conflict` with line evidence —
//!   never a guess, never a silent skip.
//! - **Bounds everywhere (INV-13):** patch size, file count and
//!   per-file hunk count are capped ([`PatchLimits`]).

use crate::apply::{
    ApplyLimits, ApplyMode, ApplyOptions, PlannedFile, apply_artifact, apply_branch, head_sha,
    run_git,
};
use crate::health_secrets::ScanOptions;
use crate::patch_parse;
use crate::patch_place::{place_hunks, place_search_replace};
use crate::worktrees::list_worktrees;
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};

/// The patch-text cap (INV-13): a response body past this is refused
/// before parsing.
pub const MAX_PATCH_BYTES: usize = 4 * 1024 * 1024;

/// The per-patch file-entry cap (INV-13).
pub const MAX_PATCH_FILES: usize = 2_000;

/// The per-file hunk cap (INV-13).
pub const MAX_PATCH_HUNKS_PER_FILE: usize = 1_000;

/// The default context-drift tolerance (T2): how far a hunk may slide
/// from its header position before the match is refused.
pub const DEFAULT_FUZZ: usize = 8;

/// Which vendor convention produced the entry (T1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchSource {
    /// A `diff --git` / unified-diff section.
    UnifiedDiff,
    /// An Aider/Cline-style `<<<<<<< SEARCH` … `>>>>>>> REPLACE` block.
    SearchReplace,
    /// A path-annotated code fence (whole-file content).
    PathFence,
}

/// The placement certainty (T1 "with confidence scoring"): git headers
/// are authoritative, inferred shapes are graded down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PatchConfidence {
    /// Explicit git headers or a resolvable explicit path with an exact
    /// match.
    High,
    /// A path-annotated fence, a bare unified diff, or a whole-file
    /// overwrite of an existing file.
    Medium,
    /// The target path had to be guessed (or could not be resolved).
    Low,
}

/// One hunk of a unified diff (T1): the `@@` header plus its body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchHunk {
    /// The 1-based old-file start.
    pub old_start: u32,
    /// The old-file line count.
    pub old_count: u32,
    /// The 1-based new-file start.
    pub new_start: u32,
    /// The new-file line count.
    pub new_count: u32,
    /// The body lines (context/add/delete) in file order.
    pub lines: Vec<PatchLine>,
}

/// The kind of one hunk body line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchLineKind {
    /// Unchanged context (` `).
    Context,
    /// Added (`+`).
    Add,
    /// Removed (`-`).
    Delete,
}

/// One hunk body line (T1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchLine {
    /// The line kind.
    pub kind: PatchLineKind,
    /// The line text (prefix stripped).
    pub text: String,
}

/// The edit one entry carries (T1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchEdit {
    /// Whole-file content (a path-annotated fence).
    Full { content: String },
    /// Unified-diff hunks to place.
    Hunks { hunks: Vec<PatchHunk> },
    /// A SEARCH/REPLACE block.
    SearchReplace { search: String, replace: String },
    /// The file is deleted by the patch (`+++ /dev/null`).
    DeleteFile,
}

/// One parsed patch entry (T1): a target path plus its edit, its source
/// convention, the confidence score and any parser warnings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchEntry {
    /// The normalized target path; `None` when no convention resolved a
    /// path (a [`PatchConfidence::Low`] entry the applier reports as a
    /// conflict — the path is never guessed).
    pub path: Option<PathBuf>,
    /// The path exactly as the response carried it (review evidence).
    pub raw_path: String,
    /// The edit to apply.
    pub edit: PatchEdit,
    /// The vendor convention that produced the entry.
    pub source: PatchSource,
    /// The confidence score (T1).
    pub confidence: PatchConfidence,
    /// The parser warnings (inferred paths, collapsed hunks, …).
    pub warnings: Vec<String>,
}

/// The parsed patch (T1): the entries in response order plus document
/// warnings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PatchDocument {
    /// The entries (T1).
    pub entries: Vec<PatchEntry>,
    /// Document-level warnings (skipped regions, …).
    pub warnings: Vec<String>,
}

/// The parse and placement bounds (INV-13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatchLimits {
    /// The maximum patch text bytes.
    pub max_bytes: usize,
    /// The maximum file entries.
    pub max_files: usize,
    /// The maximum hunks per file.
    pub max_hunks_per_file: usize,
}

impl Default for PatchLimits {
    fn default() -> Self {
        Self {
            max_bytes: MAX_PATCH_BYTES,
            max_files: MAX_PATCH_FILES,
            max_hunks_per_file: MAX_PATCH_HUNKS_PER_FILE,
        }
    }
}

/// The patch-apply configuration (T2/T3).
#[derive(Debug, Clone)]
pub struct PatchOptions<'a> {
    /// The session slug (the M140 branch middle segment).
    pub session_slug: &'a str,
    /// The short discriminator (the artifact's sha prefix).
    pub short: &'a str,
    /// The deletion semantics handed to the M140 pipeline (the patch's
    /// own deletions need [`ApplyMode::PatchOnly`], the default flow).
    pub mode: ApplyMode,
    /// Where worktrees are created (`None` = beside the repository).
    pub parent_dir: Option<&'a Path>,
    /// The M85 scan configuration for the secret gate.
    pub scan: ScanOptions,
    /// Confirm credential-shaped paths (T3).
    pub confirm_sensitive: bool,
    /// Confirm pipeline-critical paths — CI config, custom hooks dirs and
    /// shell rc files (M158 T2: "block writes to sensitive paths by
    /// default (hooks, CI config) with explicit override").
    pub confirm_pipeline_critical: bool,
    /// The parse bounds (INV-13).
    pub limits: PatchLimits,
    /// **T2/A2** — preview mode: compute everything, write nothing.
    pub dry_run: bool,
    /// The context-drift tolerance in lines (T2).
    pub fuzz: usize,
}

/// One file's apply outcome (T2 "per-hunk accept/reject" rides the
/// per-file status the caller acts on).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchFileReport {
    /// The normalized target path.
    pub path: String,
    /// The outcome: placed, or the precise conflict reason.
    pub status: PatchStatus,
    /// The entry's confidence score.
    pub confidence: PatchConfidence,
    /// The placement/parser warnings (drift, whitespace normalization).
    pub warnings: Vec<String>,
    /// The computed final content (empty for deletions) — the dry run
    /// preview is byte-identical to what the apply writes (A2).
    pub content: String,
}

/// One file's outcome (T2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchStatus {
    /// The edit was placed deterministically.
    Applied,
    /// The edit conflicts — the reason carries line evidence (A1
    /// "precise conflict reports").
    Conflict {
        /// Why the placement failed (positions, expected vs found).
        reason: String,
    },
}

/// The patch-apply report (T2/A2): the plan both the dry run and the
/// real apply return.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PatchReport {
    /// Whether this run was a preview.
    pub dry_run: bool,
    /// The applied branch (`None` for a dry run).
    pub branch: Option<String>,
    /// The isolated worktree (`None` for a dry run).
    pub worktree_path: Option<PathBuf>,
    /// The base commit the plan was computed against.
    pub base_sha: String,
    /// The branch HEAD after the apply (`None` for a dry run).
    pub head_sha: Option<String>,
    /// The per-file reports, in response order.
    pub files: Vec<PatchFileReport>,
    /// How many files applied.
    pub applied_count: usize,
    /// How many files conflicted.
    pub conflict_count: usize,
    /// The bounded change preview (the patch flow's own stat, computed
    /// identically for dry and real runs — A2).
    pub diff_stat: String,
}

/// Parses a patch document (T1).
///
/// # Errors
///
/// [`anyhow::Error`] when the patch exceeds [`PatchLimits::max_bytes`].
pub fn parse_patch(text: &str, limits: &PatchLimits) -> Result<PatchDocument> {
    patch_parse::parse(text, limits)
}

/// **T1/T2/T3** — parses the response, places every entry against the
/// base revision, and lands the result in the isolated worktree through
/// the M140 pipeline. The dry run computes the identical plan without
/// writing (A2).
///
/// # Errors
///
/// [`anyhow::Error`] when the repository is unusable, a hostile or
/// sensitive path is refused (`E3004`/`E4002`), or the M140 pipeline
/// fails (the secret gate among them).
pub fn apply_patch(
    repo_path: &Path,
    text: &str,
    options: &PatchOptions<'_>,
) -> Result<PatchReport> {
    let document = patch_parse::parse(text, &options.limits)?;
    // T3 resumable: an existing apply worktree is the placement surface —
    // its state already carries the earlier applies of this branch, so a
    // re-apply (and the dry run previewing it) computes against *it*,
    // not against a fresh checkout of HEAD.
    let branch = apply_branch(options.session_slug, options.short)?;
    let existing = list_worktrees(repo_path)?
        .into_iter()
        .find(|w| !w.prunable && w.branch == branch)
        .map(|w| w.path);
    let base = match &existing {
        Some(_) => run_git(repo_path, &["merge-base", &branch, "HEAD"])?
            .trim()
            .to_string(),
        None => head_sha(repo_path)?,
    };
    let mut files = Vec::new();
    let mut planned: Vec<PlannedFile> = Vec::new();

    for entry in &document.entries {
        let report_path = entry.path.as_ref().map_or_else(
            || entry.raw_path.clone(),
            |path| path.to_string_lossy().into_owned(),
        );
        let Some(path) = entry.path.clone() else {
            // The path is data, never a guess (INV-11/INV-15): a
            // pathless entry is a precise conflict.
            files.push(PatchFileReport {
                path: report_path,
                status: PatchStatus::Conflict {
                    reason: "no resolvable target path — name the file in the response".to_string(),
                },
                confidence: entry.confidence,
                warnings: entry.warnings.clone(),
                content: String::new(),
            });
            continue;
        };
        match crate::apply_guard::classify_path(&path) {
            Some(crate::apply_guard::GuardClass::Credential) if !options.confirm_sensitive => {
                bail!(
                    "E4002: patch touches sensitive path {}; pass confirm_sensitive to apply it",
                    path.display()
                );
            }
            Some(crate::apply_guard::GuardClass::PipelineCritical)
                if !options.confirm_pipeline_critical =>
            {
                bail!(
                    "E4002: patch touches pipeline-critical path {}; pass confirm_pipeline_critical to apply it (M158 T2)",
                    path.display()
                );
            }
            Some(_) | None => {}
        }
        let base_content = show_base_content(existing.as_ref(), repo_path, &base, &path);
        let outcome: Result<(String, Vec<String>), String> = match &entry.edit {
            PatchEdit::DeleteFile => {
                planned.push(PlannedFile { path, bytes: None });
                Ok((String::new(), Vec::new()))
            }
            PatchEdit::Full { content } => {
                let mut warnings = entry.warnings.clone();
                if base_content.is_some() {
                    warnings.push("whole-file edit overwrites the existing file".to_string());
                }
                planned.push(PlannedFile {
                    path,
                    bytes: Some(content.as_bytes().to_vec()),
                });
                Ok((content.clone(), warnings))
            }
            PatchEdit::Hunks { hunks } => {
                place_hunks(base_content.as_deref().unwrap_or(""), hunks, options.fuzz).map(
                    |(content, mut warnings)| {
                        warnings.extend(entry.warnings.clone());
                        planned.push(PlannedFile {
                            path: path.clone(),
                            bytes: Some(content.as_bytes().to_vec()),
                        });
                        (content, warnings)
                    },
                )
            }
            PatchEdit::SearchReplace { search, replace } => {
                place_search_replace(base_content.as_deref().unwrap_or(""), search, replace).map(
                    |(content, mut warnings)| {
                        warnings.extend(entry.warnings.clone());
                        planned.push(PlannedFile {
                            path: path.clone(),
                            bytes: Some(content.as_bytes().to_vec()),
                        });
                        (content, warnings)
                    },
                )
            }
        };
        files.push(match outcome {
            Ok((content, warnings)) => PatchFileReport {
                path: report_path,
                status: PatchStatus::Applied,
                confidence: entry.confidence,
                warnings,
                content,
            },
            Err(reason) => PatchFileReport {
                path: report_path,
                status: PatchStatus::Conflict { reason },
                confidence: entry.confidence,
                warnings: entry.warnings.clone(),
                content: String::new(),
            },
        });
    }

    let applied_count = files
        .iter()
        .filter(|file| matches!(file.status, PatchStatus::Applied))
        .count();
    let conflict_count = files.len() - applied_count;
    let diff_stat = render_stat(&files);

    if options.dry_run {
        return Ok(PatchReport {
            dry_run: true,
            branch: None,
            worktree_path: None,
            base_sha: base,
            head_sha: None,
            files,
            applied_count,
            conflict_count,
            diff_stat,
        });
    }
    let outcome = apply_artifact(
        repo_path,
        &planned,
        &ApplyOptions {
            session_slug: options.session_slug,
            short: options.short,
            mode: options.mode,
            parent_dir: options.parent_dir,
            scan: options.scan.clone(),
            confirm_sensitive: options.confirm_sensitive,
            confirm_pipeline_critical: options.confirm_pipeline_critical,
            limits: ApplyLimits::default(),
        },
    )?;
    Ok(PatchReport {
        dry_run: false,
        branch: Some(outcome.branch),
        worktree_path: Some(outcome.worktree_path),
        base_sha: outcome.base_sha,
        head_sha: Some(outcome.head_sha),
        files,
        applied_count,
        conflict_count,
        diff_stat,
    })
}

/// Reads one file's placement content (T3/A2): a reused worktree's
/// current file (the branch already carries the earlier applies), or the
/// base revision's blob for a fresh apply. `None` when the file does not
/// exist there (a new file) or `git` refuses the read — the placement
/// then conflicts honestly instead of failing the patch (INV-15).
fn show_base_content(
    worktree: Option<&PathBuf>,
    repo_path: &Path,
    base: &str,
    path: &Path,
) -> Option<String> {
    if let Some(worktree) = worktree {
        let current = std::fs::read_to_string(worktree.join(path)).ok();
        if let Some(content) = &current {
            // T3 idempotency: a worktree file identical to the branch HEAD
            // is a *committed* state, not a resume state — the placement
            // base is the base revision, so re-applying the same patch
            // recomputes the committed tree and lands byte-identically
            // (no new commit). A dirty file stays the placement surface
            // (the resume semantics the module doc pins).
            let head_spec = format!("HEAD:{}", path.to_string_lossy());
            if run_git(worktree, &["show", &head_spec]).ok().as_deref() == Some(content.as_str()) {
                let base_spec = format!("{base}:{}", path.to_string_lossy());
                return run_git(repo_path, &["show", &base_spec]).ok();
            }
        }
        return current;
    }
    let spec = format!("{base}:{}", path.to_string_lossy());
    run_git(repo_path, &["show", &spec]).ok()
}

/// Renders the bounded change preview both the dry run and the apply
/// return (A2: one implementation, byte-identical). The authoritative
/// `git diff --stat` stays on the M140 [`crate::apply::ApplyOutcome`];
/// this preview is the placement surface.
fn render_stat(files: &[PatchFileReport]) -> String {
    let applied: Vec<&str> = files
        .iter()
        .filter(|file| matches!(file.status, PatchStatus::Applied))
        .map(|file| file.path.as_str())
        .collect();
    if applied.is_empty() {
        return String::new();
    }
    let rows: Vec<String> = applied.iter().map(|path| format!(" {path}")).collect();
    let mut stat = rows.join("\n");
    stat.push('\n');
    stat
}
