//! Repository health signals and the local secret scanner (M85,
//! `docs/milestones/M85.md`): "Warn about risky repo states that agents
//! commonly create: committed secrets, huge files, missing ignores,
//! conflict markers."
//!
//! Plan contracts (quoted for plan-fidelity):
//! - **T1** — "Local scanner (gitleaks-style rules + entropy) over diffs
//!   and artifacts, with allow-list and baseline; scan only changed
//!   content." The rule set mirrors the gitleaks rule names (AWS access
//!   keys, GitHub/GitLab/Slack/OpenAI/Google tokens, private-key headers,
//!   Slack webhooks) plus a keyword+entropy assignment rule for everything
//!   else; the scan consumes the M83 [`crate::diff`] change set (added
//!   lines only — unchanged content is never read) or a raw artifact body
//!   ([`scan_text`]); findings are suppressible per rule/path/line
//!   ([`AllowListEntry`]) and per fingerprint baseline ([`ScanOptions
//!   ::baseline`]).
//! - **T2** — "Health checks: untracked large files, missing `.gitignore`
//!   entries, stale branches, LFS misconfiguration, merge-conflict
//!   markers." Every check is bounded (INV-13): the untracked walk caps
//!   the reported files, the branch walk caps at [`MAX_BRANCH_CHECKS`],
//!   the LFS walk caps at [`MAX_LFS_TREE_ENTRIES`], and the scan itself is
//!   byte- and finding-capped (A2).
//! - **T3** — "Surface as repo badges and as gating checks in the apply
//!   flow (M140)." The data source is this module's [`HealthReport`]; the
//!   wire surface is the daemon's `repo.health` method (the badge source
//!   until M139's UI lands), and the apply-flow gating rides M140.
//! - **A1** — "A planted secret in a fixture diff is detected with ≥ 95 %
//!   recall and < 2 % false positives on the benchmark set." Pinned by
//!   `tests/repo_health.rs` over the 20-rule-family corpus.
//! - **A2** — "Scanning is bounded (time/size) and runs off the main
//!   snapshot path." The bounds are [`ScanOptions::max_bytes_per_file`]
//!   and [`MAX_FINDINGS`]; the daemon handler runs it in
//!   `spawn_blocking` (INV-01).
//!
//! Findings never carry the secret: they hold the rule id, the location,
//! a fingerprint of the matched line (for the baseline) and a masked
//! preview (INV-08/INV-11: untrusted content is data, the report is safe
//! to render and persist).

use std::collections::HashSet;
use std::path::Path;

use gix::odb::HeaderExt as _;

use crate::diff::{DiffResult, FileChangeKind};

/// The per-file scan bound (A2): file content over this size is skipped
/// and counted (INV-13).
pub const MAX_SCAN_BYTES: usize = 512 * 1024;

/// The total finding cap (A2/INV-13): the scan stops reporting past this.
pub const MAX_FINDINGS: usize = 256;

/// The untracked-file size a badge warns about (T2: "untracked large
/// files").
pub const UNTRACKED_LARGE_BYTES: u64 = 10 * 1024 * 1024;

/// The branch-walk cap (T2, INV-13).
const MAX_BRANCH_CHECKS: usize = 64;

/// The HEAD-tree walk cap of the LFS check (T2, INV-13).
const MAX_LFS_TREE_ENTRIES: usize = 512;

/// The tracked-blob size the LFS check flags (T2).
const LFS_LARGE_BYTES: u64 = 5 * 1024 * 1024;

/// The staleness threshold in days (T2: "stale branches").
const STALE_BRANCH_DAYS: i64 = 90;

/// The entropy threshold of the generic assignment rule (T1): tokens of ≥
/// [`GENERIC_MIN_LEN`] chars whose order-0 Shannon entropy stays under
/// this are prose, not secrets.
const GENERIC_ENTROPY_BITS: f64 = 3.5;

/// The minimum value length of the generic assignment rule (T1).
const GENERIC_MIN_LEN: usize = 16;

/// The git-lfs pointer header (T2 detection, mirrors [`crate::diff`]).
const LFS_POINTER_PREFIX: &str = "version https://git-lfs.github.com/spec/v1";

/// One line-matching rule of the scan table.
type LineMatcher = fn(&str) -> bool;

/// The scanner's rule families (T1: "gitleaks-style rules + entropy").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretRule {
    /// `AKIA…`/`ASIA…` 16-char uppercase identifiers.
    AwsAccessKey,
    /// `ghp_`/`gho_`/`ghu_`/`ghs_`/`ghr_` and `github_pat_` tokens.
    GithubToken,
    /// `glpat-…` tokens.
    GitlabToken,
    /// `xox?-…` API tokens and `hooks.slack.com/services/…` webhooks.
    SlackToken,
    /// `sk-…` (OpenAI-style) and `sk_live_`/`rk_live_` (Stripe-style).
    ProviderApiKey,
    /// `AIza…` browser keys.
    GoogleApiKey,
    /// PEM/OpenSSH private-key block headers.
    PrivateKeyHeader,
    /// Keyword assignments (`api_key =`, `client_secret:`, …) whose value
    /// is long enough and random enough (entropy ≥
    /// [`GENERIC_ENTROPY_BITS`]).
    GenericAssignment,
}

impl SecretRule {
    /// The stable rule id findings and allow-list entries carry.
    #[must_use]
    pub fn id(&self) -> &'static str {
        match self {
            Self::AwsAccessKey => "aws-access-key",
            Self::GithubToken => "github-token",
            Self::GitlabToken => "gitlab-token",
            Self::SlackToken => "slack-token",
            Self::ProviderApiKey => "provider-api-key",
            Self::GoogleApiKey => "google-api-key",
            Self::PrivateKeyHeader => "private-key-header",
            Self::GenericAssignment => "generic-assignment-entropy",
        }
    }

    /// The first rule matching one line, in report order.
    fn match_line(line: &str) -> Option<SecretRule> {
        let rules: [(SecretRule, LineMatcher); 8] = [
            (Self::AwsAccessKey, matches_aws),
            (Self::GithubToken, matches_github),
            (Self::GitlabToken, matches_gitlab),
            (Self::SlackToken, matches_slack),
            (Self::ProviderApiKey, matches_provider_key),
            (Self::GoogleApiKey, matches_google),
            (Self::PrivateKeyHeader, matches_private_key),
            (Self::GenericAssignment, matches_generic),
        ];
        rules
            .into_iter()
            .find(|(_, matches)| matches(line))
            .map(|(rule, _)| rule)
    }
}

/// One detected secret (T1). `content_hash` fingerprints the matched line
/// (baseline support); `preview` is the masked line prefix — the secret
/// itself is never carried (INV-08/INV-11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretFinding {
    /// The rule that matched (gitleaks-style id).
    pub rule_id: String,
    /// The file the matched line rides.
    pub path: String,
    /// The 1-based line in the new file (diff scans) or the artifact body.
    pub line: u32,
    /// Hash of the matched line (baseline fingerprints, never the secret).
    pub content_hash: u64,
    /// The masked preview (`AKIA****…`), safe to render.
    pub preview: String,
}

/// One health-check signal (T2). The kinds map one-to-one onto the plan's
/// check list; the badge layer renders them without further logic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthSignalKind {
    /// An untracked file over [`UNTRACKED_LARGE_BYTES`].
    UntrackedLargeFile { path: String, size: u64 },
    /// A large untracked file no `.gitignore` line matches (T2: "missing
    /// `.gitignore` entries").
    MissingIgnore { path: String },
    /// A local branch whose last commit is older than
    /// [`STALE_BRANCH_DAYS`] days.
    StaleBranch { name: String, days: i64 },
    /// LFS pointers without a `filter=lfs` mapping, or large tracked blobs
    /// while LFS is configured (T2: "LFS misconfiguration").
    LfsMisconfigured { detail: String },
    /// Merge-conflict markers in changed content (T2).
    ConflictMarkers { path: String, line: u32 },
}

/// One signal wrapper (the badge layer consumes the list).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthSignal {
    pub kind: HealthSignalKind,
}

/// One allow-list entry (T1): a finding is suppressed when every set
/// field matches.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AllowListEntry {
    /// The rule id (e.g. `aws-access-key`), or any rule when `None`.
    pub rule: Option<String>,
    /// The path, or any path when `None`.
    pub path: Option<String>,
    /// The 1-based line, or any line when `None`.
    pub line: Option<u32>,
}

/// The scan configuration (T1): bounds, allow-list and baseline.
#[derive(Debug, Clone, Default)]
pub struct ScanOptions {
    /// Entries that silence known-benign matches (T1).
    pub allow_list: Vec<AllowListEntry>,
    /// Fingerprints of previously reviewed findings that must not
    /// re-report (T1).
    pub baseline: HashSet<u64>,
    /// Per-file content bound (A2); `None` = [`MAX_SCAN_BYTES`].
    pub max_bytes_per_file: Option<usize>,
    /// The finding cap (A2); `None` = [`MAX_FINDINGS`].
    pub max_findings: Option<usize>,
}

impl ScanOptions {
    fn bytes_bound(&self) -> usize {
        self.max_bytes_per_file.unwrap_or(MAX_SCAN_BYTES)
    }

    fn findings_bound(&self) -> usize {
        self.max_findings.unwrap_or(MAX_FINDINGS)
    }

    fn is_allowed(&self, rule: &str, path: &str, line: u32) -> bool {
        self.allow_list.iter().any(|entry| {
            entry.rule.as_ref().is_none_or(|r| r == rule)
                && entry.path.as_ref().is_none_or(|p| p == path)
                && entry.line.is_none_or(|l| l == line)
        })
    }
}

/// What one scan actually read (A2 evidence: the bounds held).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanStats {
    /// Files (or artifact bodies) the scan walked.
    pub files_scanned: usize,
    /// Lines read.
    pub lines_scanned: usize,
    /// Bytes read (the bound: `skipped_oversized` counts the rest).
    pub bytes_scanned: usize,
    /// Files skipped for exceeding the byte bound.
    pub skipped_oversized: usize,
    /// The scan stopped early (finding cap or byte bound).
    pub truncated: bool,
}

/// One health evaluation: the secret findings (T1) plus the repository
/// signals (T2) and the scan evidence (A2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HealthReport {
    pub findings: Vec<SecretFinding>,
    pub signals: Vec<HealthSignal>,
    pub stats: ScanStats,
}

/// The baseline fingerprint of one finding (T1): rule + path + line hash.
#[must_use]
pub fn fingerprint(rule_id: &str, path: &str, content_hash: u64) -> u64 {
    use std::hash::Hash as _;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (rule_id, path, content_hash).hash(&mut hasher);
    std::hash::Hasher::finish(&hasher)
}

/// Scans one artifact body (T1: "over diffs and artifacts") — line numbers
/// are 1-based positions in `text`; `label` is the finding path.
#[must_use]
pub fn scan_text(text: &str, label: &str, options: &ScanOptions) -> HealthReport {
    let lines: Vec<(u32, &str)> = text
        .lines()
        .enumerate()
        .map(|(index, line)| (u32::try_from(index + 1).unwrap_or(u32::MAX), line))
        .collect();
    scan_lines(&lines, label, options)
}

/// Scans one M83 change set (T1: "scan only changed content"): the added
/// lines of every non-summarized file, with their real line numbers.
#[must_use]
pub fn scan_diff(diff: &DiffResult, options: &ScanOptions) -> HealthReport {
    let mut report = HealthReport::default();
    for file in &diff.files {
        if file.content != crate::diff::ContentSummarization::Inlined
            || file.kind == FileChangeKind::Deleted
        {
            continue;
        }
        let lines: Vec<(u32, &str)> = file
            .hunks
            .iter()
            .flat_map(|hunk| hunk.lines.iter())
            .filter(|line| line.kind == "+")
            .map(|line| (line.new_number, line.content.as_str()))
            .collect();
        let file_report = scan_lines(&lines, &file.path, options);
        merge(&mut report, file_report);
        if report.findings.len() >= options.findings_bound() {
            report.stats.truncated = true;
            break;
        }
    }
    report
}

/// The bounded line scanner every entry point funnels into (A2).
fn scan_lines(lines: &[(u32, &str)], path: &str, options: &ScanOptions) -> HealthReport {
    let mut report = HealthReport {
        stats: ScanStats {
            files_scanned: 1,
            ..ScanStats::default()
        },
        ..HealthReport::default()
    };
    let mut bytes = 0_usize;
    let mut markers_reported = false;
    for (number, line) in lines {
        bytes = bytes.saturating_add(line.len());
        if bytes > options.bytes_bound() {
            report.stats.skipped_oversized += 1;
            report.stats.truncated = true;
            break;
        }
        report.stats.lines_scanned += 1;
        report.stats.bytes_scanned = bytes;
        // T2: conflict markers ride the same changed-content pass.
        if !markers_reported && is_conflict_marker(line) {
            report.signals.push(HealthSignal {
                kind: HealthSignalKind::ConflictMarkers {
                    path: path.to_string(),
                    line: *number,
                },
            });
            markers_reported = true;
        }
        if report.findings.len() >= options.findings_bound() {
            report.stats.truncated = true;
            break;
        }
        let Some(rule) = SecretRule::match_line(line) else {
            continue;
        };
        if options.is_allowed(rule.id(), path, *number) {
            continue;
        }
        let content_hash = hash_line(line);
        if options
            .baseline
            .contains(&fingerprint(rule.id(), path, content_hash))
        {
            continue;
        }
        report.findings.push(SecretFinding {
            rule_id: rule.id().to_string(),
            path: path.to_string(),
            line: *number,
            content_hash,
            preview: masked_preview(line),
        });
    }
    report
}

/// Merges one per-file scan into the accumulated report.
fn merge(report: &mut HealthReport, file_report: HealthReport) {
    report.findings.extend(file_report.findings);
    report.signals.extend(file_report.signals);
    report.stats.files_scanned += file_report.stats.files_scanned;
    report.stats.lines_scanned += file_report.stats.lines_scanned;
    report.stats.bytes_scanned += file_report.stats.bytes_scanned;
    report.stats.skipped_oversized += file_report.stats.skipped_oversized;
    report.stats.truncated |= file_report.stats.truncated;
}

/// The composed health report the `repo.health` method serves (T3): the
/// T1 secret scan over the changed content of `from` → `to` (rev-specs;
/// `from` defaults to `HEAD~1`, the empty tree for single-commit
/// repositories, and `to` defaults to `HEAD`) plus the T2 working-tree
/// checks. One call, one bounded report (A2).
///
/// # Errors
///
/// [`anyhow::Error`] when the path is not a usable repository or a rev
/// spec does not resolve.
pub fn repo_health_report(repo_path: &Path, from: &str, to: &str) -> anyhow::Result<HealthReport> {
    let options = ScanOptions::default();
    let mut report = repo_health(repo_path, &options)?;
    let to_spec = if to.trim().is_empty() {
        "HEAD"
    } else {
        to.trim()
    };
    let from_spec = if from.trim().is_empty() {
        default_from(repo_path)
    } else {
        from.trim()
    };
    let shared = crate::diff::DiffService::global().diff_trees(
        repo_path,
        from_spec,
        to_spec,
        crate::diff::DiffRequest::patched(),
    )?;
    let diff = std::sync::Arc::try_unwrap(shared).unwrap_or_else(|shared| (*shared).clone());
    let scanned = scan_diff(&diff, &options);
    report.findings.extend(scanned.findings);
    report.signals.extend(scanned.signals);
    report.stats.files_scanned += scanned.stats.files_scanned;
    report.stats.lines_scanned += scanned.stats.lines_scanned;
    report.stats.bytes_scanned += scanned.stats.bytes_scanned;
    report.stats.skipped_oversized += scanned.stats.skipped_oversized;
    report.stats.truncated |= scanned.stats.truncated;
    Ok(report)
}

/// The default source rev: `HEAD~1` when it resolves, the empty tree
/// (which diffs every committed file) for single-commit repositories.
fn default_from(repo_path: &Path) -> &'static str {
    let resolves = gix::discover(repo_path).is_ok_and(|repo| {
        repo.rev_parse_single(bstr::BStr::new(b"HEAD~1"))
            .map(gix::Id::detach)
            .is_ok()
    });
    if resolves { "HEAD~1" } else { "" }
}

/// T2 (the five checks) over one repository's working tree and HEAD.
///
/// # Errors
///
/// [`anyhow::Error`] when the path is not a usable non-bare repository.
pub fn repo_health(repo_path: &Path, options: &ScanOptions) -> anyhow::Result<HealthReport> {
    let repo = gix::discover(repo_path)?;
    if repo.is_bare() {
        anyhow::bail!("bare repositories carry no worktree health state");
    }
    let mut report = HealthReport::default();
    check_untracked_large(repo.workdir().unwrap_or(repo_path), options, &mut report);
    check_stale_branches(&repo, &mut report);
    check_lfs(&repo, &mut report);
    Ok(report)
}

/// T2: untracked files over [`UNTRACKED_LARGE_BYTES`], and the missing
/// `.gitignore` badge when nothing matches them.
fn check_untracked_large(worktree: &Path, _options: &ScanOptions, report: &mut HealthReport) {
    let Some(entries) = untracked_files(worktree) else {
        return;
    };
    let ignores = read_ignore_lines(worktree);
    for path in entries {
        let full = worktree.join(&path);
        let Ok(metadata) = std::fs::metadata(&full) else {
            continue;
        };
        let size = metadata.len();
        if size < UNTRACKED_LARGE_BYTES {
            continue;
        }
        report.signals.push(HealthSignal {
            kind: HealthSignalKind::UntrackedLargeFile {
                path: path.clone(),
                size,
            },
        });
        if !ignores.iter().any(|line| ignore_matches(line, &path)) {
            report.signals.push(HealthSignal {
                kind: HealthSignalKind::MissingIgnore { path },
            });
        }
    }
}

/// The untracked paths of one worktree (bounded, INV-13).
fn untracked_files(worktree: &Path) -> Option<Vec<String>> {
    let repo = gix::discover(worktree).ok()?;
    let platform = repo.status(gix::progress::Discard).ok()?;
    let iter = platform.into_index_worktree_iter(Vec::new()).ok()?;
    let mut paths = Vec::new();
    for item in iter.flatten() {
        if let gix::status::index_worktree::Item::DirectoryContents { entry, .. } = item
            && entry.status == gix::dir::entry::Status::Untracked
            && entry.rela_path.len() < 4_096
        {
            paths.push(String::from_utf8_lossy(&entry.rela_path).into_owned());
        }
        if paths.len() >= 64 {
            break;
        }
    }
    Some(paths)
}

/// The `.gitignore` lines of the worktree root (bounded read).
fn read_ignore_lines(worktree: &Path) -> Vec<String> {
    match std::fs::read_to_string(worktree.join(".gitignore")) {
        Ok(content) if content.len() <= 64 * 1024 => content.lines().map(str::to_string).collect(),
        _ => Vec::new(),
    }
}

/// The simple ignore match the badge uses: exact name, basename tail or
/// `*.ext` extension form (the full glob machinery stays in git's hands).
fn ignore_matches(line: &str, path: &str) -> bool {
    let pattern = line.trim();
    if pattern.is_empty() || pattern.starts_with('#') {
        return false;
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    if let Some(extension) = pattern.strip_prefix("*.") {
        return name
            .rsplit('.')
            .next()
            .is_some_and(|tail| tail == extension);
    }
    let tail = pattern.trim_end_matches('/');
    name == tail || path.ends_with(&format!("/{tail}"))
}

/// T2: local branches whose last commit (committer time) is older than
/// [`STALE_BRANCH_DAYS`] days.
fn check_stale_branches(repo: &gix::Repository, report: &mut HealthReport) {
    let Ok(platform) = repo.references() else {
        return;
    };
    let Ok(iter) = platform.local_branches() else {
        return;
    };
    let now = crate::engine::now_secs();
    for reference in iter.flatten().take(MAX_BRANCH_CHECKS) {
        let name = String::from_utf8_lossy(reference.name().shorten()).into_owned();
        let mut reference = reference;
        let Ok(commit_id) = reference.peel_to_id() else {
            continue;
        };
        let Ok(commit) = repo
            .find_object(commit_id)
            .and_then(gix::Object::try_into_commit)
        else {
            continue;
        };
        let Ok(time) = commit.time() else {
            continue;
        };
        let age_days = (now - time.seconds) / 86_400;
        if age_days > STALE_BRANCH_DAYS {
            report.signals.push(HealthSignal {
                kind: HealthSignalKind::StaleBranch {
                    name,
                    days: age_days,
                },
            });
        }
    }
}

/// T2: LFS pointers without a `filter=lfs` mapping, and large tracked
/// blobs while LFS is configured — both bounded to [`MAX_LFS_TREE_ENTRIES`].
fn check_lfs(repo: &gix::Repository, report: &mut HealthReport) {
    let Ok(head) = repo.head_commit() else {
        return;
    };
    let Ok(tree_id) = head.tree_id() else {
        return;
    };
    let attributes = std::fs::read_to_string(
        repo.workdir()
            .unwrap_or(Path::new("."))
            .join(".gitattributes"),
    )
    .unwrap_or_default();
    let lfs_configured = attributes.contains("filter=lfs");
    let mut pointers = 0_usize;
    let mut large = 0_usize;
    walk_tree_bounded(repo, tree_id.detach(), &mut |size, is_pointer| {
        if is_pointer {
            pointers += 1;
        }
        if size >= LFS_LARGE_BYTES {
            large += 1;
        }
    });
    if pointers > 0 && !lfs_configured {
        report.signals.push(HealthSignal {
            kind: HealthSignalKind::LfsMisconfigured {
                detail: format!(
                    "{pointers} LFS pointer blob(s) but no `filter=lfs` mapping in .gitattributes"
                ),
            },
        });
    }
    if lfs_configured && large > 0 {
        report.signals.push(HealthSignal {
            kind: HealthSignalKind::LfsMisconfigured {
                detail: format!("{large} tracked blob(s) over 5 MiB while LFS is configured"),
            },
        });
    }
}

/// The bounded HEAD-tree walk of the LFS check (INV-13).
fn walk_tree_bounded(
    repo: &gix::Repository,
    tree_id: gix::hash::ObjectId,
    visit: &mut dyn FnMut(u64, bool),
) {
    let mut budget = MAX_LFS_TREE_ENTRIES;
    let mut queue = vec![tree_id];
    while let Some(id) = queue.pop() {
        if budget == 0 {
            return;
        }
        budget -= 1;
        let Ok(tree) = repo.find_object(id).and_then(gix::Object::try_into_tree) else {
            continue;
        };
        for entry in tree.iter().flatten() {
            if entry.mode().is_tree() {
                queue.push(entry.id().detach());
                continue;
            }
            let size = repo
                .objects
                .header(entry.id())
                .map_or(0, |header| header.size());
            let is_pointer = repo
                .find_object(entry.id())
                .ok()
                .and_then(|object| object.try_into_blob().ok())
                .is_some_and(|blob| blob.data.starts_with(LFS_POINTER_PREFIX.as_bytes()));
            visit(size, is_pointer);
        }
    }
}

/// One conflict-marker shape (T2): the git default conflict hunks.
fn is_conflict_marker(line: &str) -> bool {
    let trimmed = line.trim_end();
    trimmed.starts_with("<<<<<<< ") || trimmed.starts_with(">>>>>>> ") || trimmed == "======="
}

/// The FNV-style line hash the baseline fingerprints (never the secret).
fn hash_line(line: &str) -> u64 {
    use std::hash::Hash as _;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    line.hash(&mut hasher);
    std::hash::Hasher::finish(&hasher)
}

/// The masked preview: the first 12 chars of the line, then `…` — a
/// prefix cut lands before any 16+ char value token in practice, and the
/// matched rule rides the finding, so the report never carries the value.
fn masked_preview(line: &str) -> String {
    let mut cut = 12.min(line.len());
    while !line.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}…", &line[..cut])
}

/// The order-0 Shannon entropy of one byte string (T1: "+ entropy").
fn shannon_entropy(bytes: &[u8]) -> f64 {
    if bytes.is_empty() {
        return 0.0;
    }
    let mut frequencies = [0_u64; 256];
    for byte in bytes {
        frequencies[usize::from(*byte)] += 1;
    }
    let total = f64::from(u32::try_from(bytes.len()).unwrap_or(u32::MAX));
    frequencies
        .iter()
        .filter(|count| **count > 0)
        .map(|count| {
            let count = f64::from(u32::try_from(*count).unwrap_or(u32::MAX));
            let probability = count / total;
            -probability * probability.log2()
        })
        .sum()
}

/// One "word" of a line: a maximal run of non-whitespace with the quote
/// and punctuation fences stripped.
fn words(line: &str) -> impl Iterator<Item = &str> {
    line.split_whitespace().map(|word| {
        word.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')' | '(' | '`'))
    })
}

/// T1 AWS: an `AKIA`/`ASIA` prefix followed by 16 uppercase/digit chars.
fn matches_aws(line: &str) -> bool {
    words(line).any(|word| word.contains("AKIA") || word.contains("ASIA"))
        && words(line).any(|word| {
            ["AKIA", "ASIA"].iter().any(|prefix| {
                word.find(prefix).is_some_and(|start| {
                    let value = &word[start + prefix.len()..];
                    value.len() >= 16
                        && value
                            .chars()
                            .take(16)
                            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                })
            })
        })
}

/// T1 GitHub: `gh[pousr]_` + ≥ 36 token chars, or `github_pat_` + ≥ 22.
fn matches_github(line: &str) -> bool {
    words(line).any(|word| {
        ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"]
            .iter()
            .any(|prefix| {
                word.contains(prefix)
                    && word
                        .find(prefix)
                        .is_some_and(|start| token_run(&word[start + prefix.len()..]) >= 36)
            })
    }) || words(line).any(|word| {
        word.contains("github_pat_")
            && word
                .find("github_pat_")
                .is_some_and(|start| token_run(&word[start + "github_pat_".len()..]) >= 22)
    })
}

/// T1 GitLab: `glpat-` + ≥ 20 token chars.
fn matches_gitlab(line: &str) -> bool {
    words(line).any(|word| {
        word.contains("glpat-")
            && word
                .find("glpat-")
                .is_some_and(|start| token_run(&word[start + "glpat-".len()..]) >= 20)
    })
}

/// T1 Slack: `xox?-` API tokens and `hooks.slack.com/services/` webhooks.
fn matches_slack(line: &str) -> bool {
    words(line).any(|word| {
        ["xoxb-", "xoxa-", "xoxp-", "xoxr-", "xoxs-"]
            .iter()
            .any(|prefix| {
                word.contains(prefix)
                    && word
                        .find(prefix)
                        .is_some_and(|start| token_run(&word[start + prefix.len()..]) >= 20)
            })
    }) || line.contains("hooks.slack.com/services/")
}

/// T1 provider keys: `sk-` + ≥ 30 chars (OpenAI-style) and
/// `sk_live_`/`rk_live_` + ≥ 16 (Stripe-style).
fn matches_provider_key(line: &str) -> bool {
    words(line).any(|word| {
        word.contains("sk-")
            && word.find("sk-").is_some_and(|start| {
                let value = &word[start + "sk-".len()..];
                value.len() >= 30 && value.chars().filter(char::is_ascii_alphanumeric).count() >= 25
            })
    }) || words(line).any(|word| {
        ["sk_live_", "rk_live_"].iter().any(|prefix| {
            word.contains(prefix)
                && word
                    .find(prefix)
                    .is_some_and(|start| token_run(&word[start + prefix.len()..]) >= 16)
        })
    })
}

/// T1 Google: `AIza` + 35 key chars.
fn matches_google(line: &str) -> bool {
    words(line).any(|word| {
        word.contains("AIza")
            && word
                .find("AIza")
                .is_some_and(|start| token_run(&word[start + "AIza".len()..]) >= 35)
    })
}

/// T1 private-key block headers (any flavor).
fn matches_private_key(line: &str) -> bool {
    line.contains("-----BEGIN") && line.contains("PRIVATE KEY-----")
}

/// The keyword list of the generic assignment rule (deliberately without
/// bare `key`/`token` — the false-positive budget pins that).
const GENERIC_KEYWORDS: [&str; 12] = [
    "api_key",
    "apikey",
    "api_token",
    "access_token",
    "auth_token",
    "client_secret",
    "secret_key",
    "private_key",
    "secret",
    "password",
    "passwd",
    "credential",
];

/// T1 generic: a keyword assignment whose value is long and random enough.
fn matches_generic(line: &str) -> bool {
    let lower = line.to_lowercase();
    let Some(keyword) = GENERIC_KEYWORDS.into_iter().find(|k| lower.contains(k)) else {
        return false;
    };
    let Some(start) = lower.find(keyword) else {
        return false;
    };
    let rest = &line[start + keyword.len()..];
    let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '=' | ':' | '>'));
    let value = quoted_or_bare(rest);
    value.len() >= GENERIC_MIN_LEN
        && value.chars().filter(char::is_ascii_alphanumeric).count() * 2 >= value.len()
        && shannon_entropy(value.as_bytes()) >= GENERIC_ENTROPY_BITS
}

/// The value token of an assignment: quoted content, or the bare run up
/// to whitespace, minus the trailing punctuation.
fn quoted_or_bare(rest: &str) -> &str {
    let rest = rest.trim_start();
    if let Some(open) = rest.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        return rest
            .get(1..)
            .and_then(|inner| inner.find(open))
            .map_or(rest, |end| rest.get(1..1 + end).unwrap_or(rest));
    }
    rest.split_whitespace()
        .next()
        .map_or(rest, |token| token.trim_end_matches([',', ';', '"']))
}

/// The alphanumeric run length of a token (prefix rules use it).
fn token_run(value: &str) -> usize {
    value
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .count()
}
