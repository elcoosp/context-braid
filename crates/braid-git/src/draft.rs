//! The commit and PR drafting helpers (M84, `docs/milestones/M84.md`):
//! "Suggest conventional commit messages and PR descriptions from diffs,
//! issues and project conventions — deterministic first, optionally
//! model-assisted later."
//!
//! Plan contracts (quoted for plan-fidelity):
//! - **T1** — "Template engine with variables (`{{branch}}`, `{{issue}}`,
//!   `{{stats}}`), repo-specific conventions detected from history and
//!   `commitlint` config." [`detect_conventions`] reads the bounded commit
//!   history (INV-13) and every parseable `commitlint` configuration shape
//!   (JSON, YAML, `package.json`, plus a bounded textual scan of the JS
//!   config — the file is read as data, never executed, INV-11); the
//!   config's `type-enum` wins, history decides everything the config does
//!   not say.
//! - **T2** — "Heuristic summarizer (file groups, scopes) with a hook for
//!   on-device models (M188)." [`summarize`] groups the change set into
//!   scope buckets, classifies the conventional type, and renders the
//!   subject in the detected style; [`SubjectRefiner`] is the synchronous,
//!   purely local hook a future on-device model implements — the API
//!   carries no client, so the draft path cannot dial out (A2).
//! - **T3** — "Provide editable draft UI and CLI `braid commit-msg`." The
//!   CLI arm lives in `braid-cli` (`cli_commit_msg.rs`) and prints the
//!   editable draft; this module carries the seams it serves
//!   ([`working_changes`] builds the index/worktree input, the rev-range
//!   input rides the M83 [`crate::diff::DiffService`]).
//! - **A1** — "Drafts follow the repo's detected style in ≥ 90 % of
//!   fixtures." Pinned by `tests/draft.rs` over ten seeded repositories.
//! - **A2** — "No network call is made." Every function here is local and
//!   total: no client types, no async, no process spawning.
//!
//! Everything is deterministic and total on hostile input (INV-11: untrusted
//! text is data); every collected list is capped (INV-13).

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::diff::FileChangeKind;

// The T1 detection half lives in [`crate::draft_conventions`], the T1
// template engine in [`crate::draft_template`] and the T3 change-set
// input builder in [`crate::draft_input`]; their surfaces re-export here
// so every public path stays `draft::*` (the API is unchanged by the M1
// A3 splits).
pub use crate::draft_conventions::detect_conventions;
pub use crate::draft_input::working_changes;
pub use crate::draft_template::{TemplateRender, TemplateVars, render_template};

/// The file-group yield cap (INV-13): a change set is summarized into at
/// most this many groups; the rest folds into the heaviest group.
pub const MAX_GROUPS: usize = 12;

/// The working-change collection cap (INV-13): [`working_changes`] reports
/// at most this many files (the CLI notes the truncation).
pub const MAX_DRAFT_FILES: usize = 10_000;

/// Directory prefixes whose next segment is the real scope (monorepo
/// layouts: `crates/engine/src/queue.rs` scopes as `engine`).
const MONOREPO_DIR_PREFIXES: [&str; 5] = ["crates/", "packages/", "apps/", "libs/", "tools/"];

/// How scopes are used in the repo's subjects (T1 history detection).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeUsage {
    /// ≥ 80 % of the conventional subjects carry a scope.
    Always,
    /// Some subjects carry a scope (20–80 %).
    Optional,
    /// < 20 % carry a scope — drafts omit it.
    Never,
}

/// The detected subject-description case rule (T1 history detection).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseRule {
    /// ≥ 80 % of descriptions start lowercase.
    Lower,
    /// ≥ 80 % start uppercase.
    Upper,
    /// No dominant case — the summarizer's own phrasing stands.
    Preserve,
}

/// The repo-specific conventions a draft follows (T1).
#[derive(Debug, Clone)]
pub struct DraftConventions {
    /// The allowed types (config `type-enum`, else observed, else the
    /// standard set), most-common first.
    pub type_enum: Vec<String>,
    /// The type history uses most (the summarizer's default pick).
    pub default_type: String,
    /// The detected scope usage.
    pub scope_usage: ScopeUsage,
    /// The detected description case rule.
    pub subject_case: CaseRule,
    /// Whether history ends subjects with a period.
    pub subject_period: bool,
    /// The detected subject budget: the 90th-percentile history length
    /// clamped to `[40, 72]`.
    pub max_subject_len: usize,
    /// The scopes history uses most, heaviest first (INV-13-capped).
    pub scope_hints: Vec<String>,
}

/// One changed file the summarizer consumes (the reduced form of a
/// [`crate::diff::FileDiff`] or an index/worktree entry).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftFileChange {
    /// The repository-relative path.
    pub path: String,
    /// The change classification.
    pub kind: FileChangeKind,
}

/// The change-set input a draft summarizes (T2).
#[derive(Debug, Clone, Default)]
pub struct DraftInput {
    /// The branch the change set rides (`{{branch}}`).
    pub branch: String,
    /// The issue references parsed from the branch/PR text (M80).
    pub issues: Vec<braid_model::issues::IssueKey>,
    /// The changed files (INV-13: capped by the caller).
    pub files: Vec<DraftFileChange>,
    /// Total added lines (0 when the path cannot count them honestly).
    pub additions: u32,
    /// Total deleted lines (0 when the path cannot count them honestly).
    pub deletions: u32,
}

/// One file group the summarizer produced (T2 "file groups, scopes").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileGroup {
    /// The group scope (the first path segment, or the monorepo pair —
    /// empty for repository-root files).
    pub scope: String,
    /// How many files the group carries.
    pub files: u32,
    /// The dominant change kind inside the group.
    pub kind: FileChangeKind,
}

impl FileGroup {
    /// The deterministic group order: heaviest first, then scope name.
    #[must_use]
    pub fn heaviest_first(a: &Self, b: &Self) -> std::cmp::Ordering {
        b.files.cmp(&a.files).then_with(|| a.scope.cmp(&b.scope))
    }
}

/// The suggested commit message (T2): subject line plus the grouped body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitDraft {
    /// The conventional subject (already in the repo's style, within the
    /// detected budget).
    pub subject: String,
    /// The body: the stats line plus one bullet per file group.
    pub body: String,
    /// The groups the body renders (heaviest first).
    pub groups: Vec<FileGroup>,
    /// The additions the draft summarizes (kept here so the body and the
    /// `{{stats}}` variable never disagree).
    pub additions: u32,
    /// The deletions the draft summarizes.
    pub deletions: u32,
}

impl CommitDraft {
    /// The `{{stats}}` variable's text: real counts when the input carried
    /// them, otherwise the honest file-only summary.
    #[must_use]
    pub fn stats_text(&self) -> String {
        let files = self.groups.iter().map(|group| group.files).sum::<u32>();
        if self.additions == 0 && self.deletions == 0 {
            return format!("{files} files");
        }
        format!(
            "+{}/-{} across {files} files",
            self.additions, self.deletions
        )
    }
}

/// The suggested pull-request description (T3's editable PR draft).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrDraft {
    /// The PR title (the commit subject).
    pub title: String,
    /// The editable PR body: summary bullets, issue refs, stats.
    pub body: String,
}

/// The on-device model hook (T2, M188 forward-compat): a purely local,
/// synchronous refinement of the heuristic subject. The draft path never
/// waits on a network (A2) — implementors must stay local.
pub trait SubjectRefiner: Send + Sync {
    /// Returns the refined subject, or `None` to keep the heuristic one.
    fn refine_subject(&self, input: &DraftInput, conventions: &DraftConventions) -> Option<String>;
}

/// Groups the change set into scope buckets (T2 "file groups, scopes"):
/// monorepo prefixes group by their second segment, other paths by the
/// first segment, root files under the empty scope. Heaviest first.
#[must_use]
pub fn group_files(files: &[DraftFileChange]) -> Vec<FileGroup> {
    let mut counts: BTreeMap<String, (u32, u32, u32)> = BTreeMap::new(); // add/mod/del
    for file in files {
        let entry = counts.entry(group_scope(&file.path)).or_insert((0, 0, 0));
        match file.kind {
            FileChangeKind::Added => entry.0 += 1,
            FileChangeKind::Deleted => entry.2 += 1,
            _ => entry.1 += 1,
        }
    }
    let mut groups: Vec<FileGroup> = counts
        .into_iter()
        .map(|(scope, (added, modified, deleted))| {
            let (files, kind) = if added >= modified && added >= deleted {
                (added.max(1), FileChangeKind::Added)
            } else if modified >= deleted {
                (modified, FileChangeKind::Modified)
            } else {
                (deleted, FileChangeKind::Deleted)
            };
            FileGroup { scope, files, kind }
        })
        .collect();
    groups.sort_by(FileGroup::heaviest_first);
    // INV-13: fold the tail into the heaviest group instead of growing.
    if groups.len() > MAX_GROUPS {
        let tail: u32 = groups[MAX_GROUPS..].iter().map(|g| g.files).sum();
        groups.truncate(MAX_GROUPS);
        groups[0].files += tail;
    }
    groups
}

/// The group scope of one path (T2): `crates/engine/src/x.rs` →
/// `crates/engine`, `src/x.rs` → `src`; root files (`main.rs`) group
/// under the empty scope.
fn group_scope(path: &str) -> String {
    let mut segments = path.split('/');
    let first = segments.next().unwrap_or("");
    let second = segments.next();
    match second {
        Some(second)
            if MONOREPO_DIR_PREFIXES
                .iter()
                .any(|prefix| format!("{first}/") == *prefix) =>
        {
            format!("{first}/{second}")
        }
        Some(_) => first.to_string(),
        None => String::new(),
    }
}

/// The short scope name a subject carries (T2): the monorepo pair
/// collapses to its second segment (`crates/engine` → `engine`).
fn short_scope(scope: &str) -> String {
    for prefix in MONOREPO_DIR_PREFIXES {
        if let Some(rest) = scope.strip_prefix(prefix) {
            return rest.split('/').next().unwrap_or(rest).to_string();
        }
    }
    scope.split('/').next().unwrap_or(scope).to_string()
}

/// Picks the subject's scope (T2): the change set's own dominant group
/// when history knows it, else the repo's most-used historical scope.
fn subject_scope(groups: &[FileGroup], conventions: &DraftConventions) -> Option<String> {
    if conventions.scope_usage == ScopeUsage::Never {
        return None;
    }
    let dominant = groups.iter().find(|group| !group.scope.is_empty());
    let short = dominant.map(|group| short_scope(&group.scope));
    if let Some(short_name) = short.clone()
        && conventions
            .scope_hints
            .iter()
            .any(|hint| hint.eq_ignore_ascii_case(&short_name))
    {
        return Some(short_name);
    }
    conventions
        .scope_hints
        .first()
        .map(|hint| short_scope(hint.as_str()))
        .or(short)
}

/// Whether every file satisfies `predicate` (an empty set vacuously does).
fn all_files(files: &[DraftFileChange], predicate: impl Fn(&DraftFileChange) -> bool) -> bool {
    files.iter().all(predicate)
}

/// Classifies the change set's conventional type (T2): uniform test, docs
/// or build change sets map directly; everything else rides the repo's
/// dominant historical type.
fn classify_type(files: &[DraftFileChange], conventions: &DraftConventions) -> String {
    if files.is_empty() {
        return conventions.default_type.clone();
    }
    let candidate = if all_files(files, |file| is_test_path(&file.path)) {
        Some("test")
    } else if all_files(files, |file| is_docs_path(&file.path)) {
        Some("docs")
    } else if all_files(files, |file| is_build_path(&file.path)) {
        Some("build")
    } else {
        None
    };
    match candidate {
        Some(kind) if conventions.type_enum.iter().any(|t| t == kind) => kind.to_string(),
        _ => conventions.default_type.clone(),
    }
}

fn is_test_path(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path.split('/')
        .any(|segment| segment == "tests" || segment == "test" || segment == "benches")
        || name.ends_with("_test.rs")
        || name.starts_with("test_")
}

fn is_docs_path(path: &str) -> bool {
    let extension = std::path::Path::new(path)
        .extension()
        .map_or(String::new(), |ext| ext.to_string_lossy().to_lowercase());
    extension == "md" || extension == "mdx" || path.starts_with("docs/")
}

fn is_build_path(path: &str) -> bool {
    const BUILD_FILES: [&str; 8] = [
        "Cargo.toml",
        "Cargo.lock",
        "package.json",
        "pnpm-lock.yaml",
        "justfile",
        "build.rs",
        "Makefile",
        "deno.lock",
    ];
    let name = path.rsplit('/').next().unwrap_or(path);
    BUILD_FILES.contains(&name) || path.starts_with(".github/workflows/")
}

/// The heuristic summarizer (T2): groups, scope, type, description, body.
///
/// # Panics
///
/// Never — the workspace denies `panic`/`unwrap`/`expect`.
#[must_use]
pub fn summarize(input: &DraftInput, conventions: &DraftConventions) -> CommitDraft {
    let groups = group_files(&input.files);
    let kind = classify_type(&input.files, conventions);
    let scope = subject_scope(&groups, conventions);
    let dominant = groups.first();
    let verb = match dominant.map_or(FileChangeKind::Modified, |group| group.kind) {
        FileChangeKind::Added => "add",
        FileChangeKind::Deleted => "remove",
        _ => "update",
    };
    let object = dominant
        .filter(|group| !group.scope.is_empty())
        .map_or_else(
            || "the workspace".to_string(),
            |group| short_scope(&group.scope),
        );
    let mut description = format!("{verb} {object}");
    description = match conventions.subject_case {
        CaseRule::Lower => {
            let mut chars = description.chars();
            match chars.next() {
                Some(first) => first.to_lowercase().collect::<String>() + chars.as_str(),
                None => description,
            }
        }
        CaseRule::Upper => {
            let mut chars = description.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => description,
            }
        }
        CaseRule::Preserve => description,
    };
    if conventions.subject_period {
        description.push('.');
    }
    let head = scope.map_or_else(|| kind.clone(), |scope| format!("{kind}({scope})"));
    let mut subject = format!("{head}: {description}");
    subject = fit_subject(subject, conventions.max_subject_len);
    let body = render_body(input, &groups);
    CommitDraft {
        subject,
        body,
        groups,
        additions: input.additions,
        deletions: input.deletions,
    }
}

/// Fits the subject into the detected budget (T1/A1): whole description
/// words are dropped while over budget, then a char-boundary truncation
/// is the last resort (never a mid-word ellipsis guess).
fn fit_subject(subject: String, budget: usize) -> String {
    if subject.chars().count() <= budget {
        return subject;
    }
    let (head, description) = subject
        .split_once(": ")
        .map_or((subject.as_str(), ""), |(h, d)| (h, d));
    let trimmed = description.trim_end_matches('.');
    let mut words: Vec<&str> = trimmed.split_whitespace().collect();
    while !words.is_empty() {
        words.pop();
        let candidate = format!("{head}: {}", words.join(" "));
        if candidate.chars().count() <= budget {
            return candidate;
        }
    }
    // The head alone is over budget: hard cap at a char boundary.
    let head_only = format!("{head}: …");
    if head_only.chars().count() <= budget {
        return head_only;
    }
    subject.chars().take(budget.saturating_sub(1)).collect()
}

/// Renders the body (T2): the stats line plus one bullet per group.
fn render_body(input: &DraftInput, groups: &[FileGroup]) -> String {
    let mut lines: Vec<String> = Vec::new();
    let files: u32 = groups.iter().map(|group| group.files).sum();
    if input.additions > 0 || input.deletions > 0 {
        lines.push(format!(
            "+{}/-{} across {files} files",
            input.additions, input.deletions
        ));
    } else {
        lines.push(format!("{files} files"));
    }
    for group in groups {
        let verb = match group.kind {
            FileChangeKind::Added => "added",
            FileChangeKind::Deleted => "removed",
            _ => "updated",
        };
        let scope = if group.scope.is_empty() {
            "root".to_string()
        } else {
            group.scope.clone()
        };
        let plural = if group.files == 1 { "file" } else { "files" };
        lines.push(format!("- {scope}: {} {plural} {verb}", group.files));
    }
    lines.join("\n")
}

/// The full draft (T2): the refiner hook (when present) refines the
/// subject; the body and the groups stay the summarizer's.
#[must_use]
pub fn draft_commit(
    input: &DraftInput,
    conventions: &DraftConventions,
    refiner: Option<&dyn SubjectRefiner>,
) -> CommitDraft {
    let mut draft = summarize(input, conventions);
    if let Some(refined) = refiner.and_then(|hook| hook.refine_subject(input, conventions))
        && !refined.trim().is_empty()
    {
        draft.subject = fit_subject(refined.trim().to_string(), conventions.max_subject_len);
    }
    draft
}

/// The PR description draft (T3): the commit subject as the title, the
/// default PR template rendered with `{{branch}}`, `{{issue}}`,
/// `{{stats}}` and the grouped summary bullets.
#[must_use]
pub fn draft_pr(input: &DraftInput, conventions: &DraftConventions) -> PrDraft {
    let draft = summarize(input, conventions);
    let issues = input
        .issues
        .iter()
        .map(|key| key.key.clone())
        .collect::<Vec<_>>()
        .join(", ");
    let mut vars = TemplateVars::new();
    vars.insert("branch", &input.branch);
    vars.insert("issue", &issues);
    vars.insert("stats", &draft.stats_text());
    let mut bullets = String::new();
    for group in &draft.groups {
        let scope = if group.scope.is_empty() {
            "repository root".to_string()
        } else {
            group.scope.clone()
        };
        writeln!(bullets, "- {scope}: {} file(s)", group.files).ok();
    }
    let template = "## Summary\n\n{{summary}}\n\n## Changes\n\n{{stats}}\n\nRefs: {{issue}}\n\nDrafted on branch `{{branch}}` — review before publishing (INV-12: previewable).\n";
    let mut full_vars = vars.clone();
    full_vars.insert("summary", bullets.trim_end());
    let rendered = render_template(template, &full_vars);
    PrDraft {
        title: draft.subject,
        body: rendered.text,
    }
}
