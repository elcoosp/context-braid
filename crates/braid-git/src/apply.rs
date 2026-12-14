//! The M140 apply pipeline (`docs/milestones/M140.md`): apply archive /
//! file artifacts safely into an isolated worktree.
//!
//! > **T1.** Pipeline: pick base (current HEAD/branch), create worktree
//! > `braid/<session>/<short>`, three-way merge or overlay with deletion
//! > semantics options (overlay/replace/patch-only), compute diff vs
//! > base, run safety/secret gates, present summary.
//! > **T3.** Idempotent re-apply, resumable, cancellable; stores mapping
//! > artifact ↔ worktree ↔ branch.
//! > **T4.** Never run artifact-provided scripts.
//! > **A1.** Applying to a repo with uncommitted changes leaves them
//! > untouched (test) and yields a reviewable branch.
//! > **A3.** Full rollback by deleting the worktree/branch restores the
//! > original state.
//!
//! Design (why this shape):
//!
//! - The user's checkout is sacred (A1): every byte lands in a fresh
//!   linked worktree created through the M68 seam
//!   ([`crate::worktrees::create_worktree`]); the main working tree is
//!   never opened for writing. Rollback (A3) deletes the worktree and
//!   the branch — the exact inverse of the two writes the pipeline made.
//! - Artifact paths are data, never instructions (INV-11):
//!   [`normalize_entry_path`] refuses absolute, parent-relative, drive
//!   and `.git` shapes before anything is written, so a hostile archive
//!   cannot escape the worktree, and entries are never executed (T4 —
//!   the pipeline only writes bytes and shells out to `git` itself).
//! - Safety is fail-closed: the M85 secret scanner
//!   ([`crate::health_secrets::scan_text`]) runs over every staged text
//!   file, and any finding blocks the commit (the findings are reported
//!   masked, never the secret); credential-shaped paths are refused
//!   unless the caller passes [`ApplyOptions::confirm_sensitive`].
//! - Re-apply is idempotent (T3/INV-14): the same
//!   `(session_slug, short)` resolves to the same
//!   `braid/<session>/<short>` branch; an existing worktree is reused
//!   (the overlay is rewritten, an identical tree produces no new
//!   commit). The durable artifact ↔ worktree ↔ branch mapping lives in
//!   the store (the M140 store seam), the pipeline stays pure git.
//! - Bounds everywhere (INV-13): archive entry count, per-file and
//!   total decompressed bytes are capped ([`ApplyLimits`]), the diff
//!   stat is truncated, every `git` subprocess runs under the M68 hard
//!   timeout (H-031 pattern).

use crate::health_secrets::{self, ScanOptions, SecretFinding};
use crate::worktrees::{WORKTREE_TIMEOUT, create_worktree, list_worktrees};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub use crate::apply_archive::{
    ApplyLimits, MAX_ARCHIVE_ENTRIES, MAX_ARCHIVE_FILE_BYTES, MAX_ARCHIVE_TOTAL_BYTES,
    extract_archive,
};

/// The branch namespace every applied artifact lands under (T1:
/// `braid/<session>/<short>`).
pub const APPLY_BRANCH_PREFIX: &str = "braid";

/// Hard cap for one `git` invocation of the pipeline (the M68 H-031
/// pattern; re-uses the worktree budget).
pub const APPLY_TIMEOUT: Duration = WORKTREE_TIMEOUT;

/// The diff-stat summary is a *preview* (T1 "present summary"), not the
/// full diff; past this many bytes it is truncated at a line boundary.
pub const MAX_DIFF_STAT_BYTES: usize = 8 * 1024;

/// The branch-segment length cap (INV-13).
const BRANCH_SEGMENT_MAX_CHARS: usize = 48;

/// The sensitive-path shapes (M141 T3: "refuse sensitive paths unless
/// confirmed") — credential stores the artifact must not overwrite
/// silently.
const SENSITIVE_EXTENSIONS: [&str; 7] = ["pem", "key", "p12", "pfx", "keystore", "jks", "kdbx"];
const SENSITIVE_DIRECTORIES: [&str; 3] = [".ssh", ".aws", ".gnupg"];
const SENSITIVE_NAMES: [&str; 4] = [".netrc", ".htpasswd", ".env", "credentials"];
const SENSITIVE_KEY_PREFIXES: [&str; 4] = ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"];

/// How deletions behave when the overlay lands (T1: "overlay/replace/
/// patch-only").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ApplyMode {
    /// Add/overwrite the artifact's files; never delete (the default,
    /// INV-12: reversible and least destructive).
    #[default]
    Overlay,
    /// The artifact is the full tree: tracked files absent from the
    /// overlay are deleted (except gitlinks).
    Replace,
    /// Only the entries the artifact itself carries apply — deletions in
    /// the plan are the patch's own, so they are honoured, but the
    /// replace-sweep never runs.
    PatchOnly,
}

impl ApplyMode {
    /// The wire vocabulary (`overlay` / `replace` / `patch_only`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Overlay => "overlay",
            Self::Replace => "replace",
            Self::PatchOnly => "patch_only",
        }
    }

    /// Parses the wire vocabulary (the CLI/store carry these strings).
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        let mode = match name {
            "overlay" => Self::Overlay,
            "replace" => Self::Replace,
            "patch_only" => Self::PatchOnly,
            _ => return None,
        };
        Some(mode)
    }
}

/// One materialization step: write `bytes` at `path`, or delete the file
/// when `bytes` is `None` (the patch's own deletions, T1 patch-only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedFile {
    /// The repo-relative, normalized target path.
    pub path: PathBuf,
    /// The file content; `None` deletes the path.
    pub bytes: Option<Vec<u8>>,
}

/// The apply configuration (T1/T3).
#[derive(Debug, Clone)]
pub struct ApplyOptions<'a> {
    /// The session slug (the `braid/<session>/<short>` middle segment).
    pub session_slug: &'a str,
    /// The short discriminator (the artifact's sha prefix).
    pub short: &'a str,
    /// The deletion semantics (T1).
    pub mode: ApplyMode,
    /// Where worktrees are created (`None` = beside the repository, the
    /// M68 default).
    pub parent_dir: Option<&'a Path>,
    /// The M85 scan configuration (allow-list / baseline) for the secret
    /// gate.
    pub scan: ScanOptions,
    /// Confirm credential-shaped paths (M141 T3: "refuse sensitive paths
    /// unless confirmed").
    pub confirm_sensitive: bool,
    /// The extraction bounds (INV-13).
    pub limits: ApplyLimits,
}

/// The apply summary (T1 "present summary"): what landed, where, and the
/// diff preview the cockpit/CLI renders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyOutcome {
    /// The applied branch (`braid/<session>/<short>`).
    pub branch: String,
    /// The isolated worktree directory.
    pub worktree_path: PathBuf,
    /// The base commit the branch split from.
    pub base_sha: String,
    /// The branch HEAD after the apply.
    pub head_sha: String,
    /// Files written (or overwritten) by this apply.
    pub files_written: usize,
    /// Files deleted (the mode's deletion semantics).
    pub files_deleted: usize,
    /// Whether a commit was created (`false` = identical re-apply, the
    /// idempotent no-op, T3/INV-14).
    pub committed: bool,
    /// The bounded `git diff --stat` preview vs the base.
    pub diff_stat: String,
    /// Whether an existing worktree/branch was reused (T3 re-apply).
    pub reused: bool,
}

/// Normalizes one artifact entry path (INV-11: paths are data). Refuses
/// absolute paths, `..` components, drive letters, `.git` components
/// (case-insensitive) and NUL bytes; collapses `.` and duplicate
/// separators; backslashes normalize to separators so a Windows-shaped
/// name cannot smuggle a subdirectory escape past the caller.
///
/// # Errors
///
/// [`anyhow::Error`] describing the refusal for every hostile shape.
pub fn normalize_entry_path(raw: &str) -> Result<PathBuf> {
    if raw.contains('\0') {
        bail!("E3004: artifact path carries a NUL byte");
    }
    let replaced = raw.replace('\\', "/");
    if replaced.starts_with('/') {
        bail!("E3004: artifact path {raw:?} is absolute");
    }
    let mut normalized = PathBuf::new();
    for component in replaced.split('/') {
        match component {
            "" | "." => {}
            ".." => bail!("E3004: artifact path {raw:?} escapes the repository"),
            _ => {
                if component.eq_ignore_ascii_case(".git") {
                    bail!("E3004: artifact path {raw:?} targets the git metadata");
                }
                if component.contains(':') {
                    bail!("E3004: artifact path {raw:?} carries a drive-letter component");
                }
                normalized.push(component);
            }
        }
    }
    if normalized.as_os_str().is_empty() {
        bail!("E3004: artifact path {raw:?} is empty");
    }
    Ok(normalized)
}

/// **M141 T3** — whether `path` is a credential shape ("refuse sensitive
/// paths unless confirmed"): environment files, key material, keychain
/// exports and the classic private-key names. The list is deliberately
/// conservative — `docs/keys.md` is documentation, not a key.
#[must_use]
pub fn is_sensitive_path(path: &Path) -> bool {
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let lower = name.to_ascii_lowercase();
    if lower == ".env" || lower.starts_with(".env.") {
        return true;
    }
    if SENSITIVE_NAMES.contains(&lower.as_str()) {
        return true;
    }
    if SENSITIVE_KEY_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        return true;
    }
    let extension = path
        .extension()
        .map_or_else(String::new, |e| e.to_string_lossy().into_owned());
    if SENSITIVE_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()) {
        return true;
    }
    path.components().any(|component| {
        SENSITIVE_DIRECTORIES.contains(
            &component
                .as_os_str()
                .to_string_lossy()
                .to_ascii_lowercase()
                .as_str(),
        )
    })
}

/// The slug of one branch segment (INV-13: bounded; INV-11: the session
/// id is data). Empty after normalization is an error surfaced by the
/// caller.
pub(crate) fn branch_segment(raw: &str) -> String {
    let mut slug = String::with_capacity(raw.len());
    let mut last_dash = false;
    for ch in raw.chars().take(BRANCH_SEGMENT_MAX_CHARS) {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
    }
    slug.trim_matches('-').to_string()
}

/// Runs one `git` invocation under the hard timeout (the M68 H-031
/// pattern), mapping failures onto coded errors the M29 mapper parses.
/// The crate-shared bounded `git` runner (the M141 patch flow reads the
/// base blob through it).
pub(crate) fn run_git(dir: &Path, args: &[&str]) -> Result<String> {
    run_git_with(dir, args, APPLY_TIMEOUT)
}

/// The configurable-deadline twin of [`run_git`] (the M68 timeout for
/// worktree metadata, [`APPLY_TIMEOUT`] for pipeline steps).
fn run_git_with(dir: &Path, args: &[&str], timeout: Duration) -> Result<String> {
    let output = run_command(dir, args, timeout)
        .ok_or_else(|| anyhow::anyhow!("git {args:?} exceeded the {timeout:?} deadline"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        bail!("git {args:?} failed: {stderr}");
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The H-031 subprocess runner: bounded, non-interactive (`stdin` nulled
/// — T4: nothing the artifact carries can feed the subprocess).
fn run_command(dir: &Path, args: &[&str], timeout: Duration) -> Option<std::process::Output> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GIT_TERMINAL_PROMPT", "0");
    let mut child = cmd.spawn().ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => break,
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill(); // best-effort teardown; not actionable.
                    let _ = child.wait(); // best-effort teardown; not actionable.
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    }
    child.wait_with_output().ok()
}

/// The abbreviated HEAD of `dir` (the pipeline's base pick, T1).
/// The crate-shared abbreviated HEAD read (the patch flow picks its
/// base with it).
pub(crate) fn head_sha(dir: &Path) -> Result<String> {
    let sha = run_git(dir, &["rev-parse", "HEAD"])?;
    Ok(sha.trim().to_string())
}

/// Truncates a preview at a line boundary (INV-13: the summary is
/// bounded even for a 10 k-file apply).
fn truncate_preview(stat: &str) -> String {
    if stat.len() <= MAX_DIFF_STAT_BYTES {
        return stat.to_string();
    }
    let mut cut = MAX_DIFF_STAT_BYTES;
    while cut > 0 && !stat.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut prefix = &stat[..cut];
    if let Some(last_line) = prefix.rfind('\n') {
        prefix = &prefix[..=last_line];
    }
    format!("{prefix}… (truncated)\n")
}

/// **T1** — the apply pipeline. Every byte lands in the isolated
/// worktree of `braid/<session>/<short>`; the caller's checkout is
/// never touched (A1), secrets block the commit (fail closed), and an
/// identical re-apply reuses the branch without a new commit (T3).
///
/// # Errors
///
/// Coded `E3004` errors for hostile/over-budget artifacts and `E4002`
/// for the unconfirmed sensitive/gate blocks,
/// `E3004`/`E4002` shapes from the M68 worktree seam, and the `git`
/// failure verbatim otherwise.
pub fn apply_artifact(
    repo_path: &Path,
    files: &[PlannedFile],
    options: &ApplyOptions<'_>,
) -> Result<ApplyOutcome> {
    let session = branch_segment(options.session_slug);
    let short = branch_segment(options.short);
    if session.is_empty() || short.is_empty() {
        bail!("E3004: session slug or short id normalizes to an empty branch segment");
    }
    let branch = format!("{APPLY_BRANCH_PREFIX}/{session}/{short}");

    // Normalize + sensitive-refuse before any filesystem effect (INV-11;
    // M141 T3).
    let mut planned = Vec::with_capacity(files.len());
    for file in files {
        let path = normalize_entry_path(&file.path.to_string_lossy())?;
        if is_sensitive_path(&path) && !options.confirm_sensitive {
            bail!(
                "E4002: artifact touches sensitive path {}; pass confirm_sensitive to apply it (unconfirmed sensitive overwrite)",
                path.display()
            );
        }
        planned.push(PlannedFile {
            path,
            bytes: file.bytes.clone(),
        });
    }

    // Reuse or create the isolated worktree (T3 idempotent re-apply).
    let existing = list_worktrees(repo_path)?
        .into_iter()
        .find(|w| !w.prunable && w.branch == branch);
    let (worktree_path, base_sha, reused) = if let Some(worktree) = existing {
        let base = run_git(repo_path, &["merge-base", &branch, "HEAD"])?
            .trim()
            .to_string();
        (worktree.path, base, true)
    } else {
        let base = head_sha(repo_path)?;
        let worktree = create_worktree_with(repo_path, &branch, options.parent_dir)?;
        (worktree, base, false)
    };

    // Materialize the overlay (T1). Writes are plain bytes (T4: nothing
    // from the artifact is ever executed).
    let mut files_written = 0usize;
    let mut files_deleted = 0usize;
    for file in &planned {
        match &file.bytes {
            Some(bytes) => {
                let target = worktree_path.join(&file.path);
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)
                        .with_context(|| format!("creating {}", file.path.display()))?;
                }
                std::fs::write(&target, bytes)
                    .with_context(|| format!("writing {}", file.path.display()))?;
                files_written += 1;
            }
            None => {
                // Overlay never deletes (INV-12); the patch's own
                // deletions (patch-only) and the replace sweep do.
                if options.mode != ApplyMode::Overlay {
                    let target = worktree_path.join(&file.path);
                    if target.is_file() {
                        std::fs::remove_file(&target)
                            .with_context(|| format!("deleting {}", file.path.display()))?;
                        files_deleted += 1;
                    }
                }
            }
        }
    }

    // Replace semantics: the artifact is the full tree (T1) — tracked
    // files absent from the overlay are deleted (gitlinks survive).
    if options.mode == ApplyMode::Replace {
        let tracked = run_git(&worktree_path, &["ls-files"])?;
        let overlay: std::collections::HashSet<&Path> =
            planned.iter().map(|f| f.path.as_path()).collect();
        for tracked_path in tracked.lines() {
            // git never lists hostile paths; skip defensively.
            let Ok(path) = normalize_entry_path(tracked_path) else {
                continue;
            };
            if overlay.contains(path.as_path()) {
                continue;
            }
            let target = worktree_path.join(&path);
            if target.is_dir() {
                continue; // a gitlink (submodule) is not a deletable file.
            }
            if target.is_file()
                && std::fs::remove_file(&target)
                    .with_context(|| format!("replacing {}", path.display()))
                    .is_ok()
            {
                files_deleted += 1;
            }
        }
    }

    // The M85 secret gate over every staged text file (fail closed —
    // the findings are reported masked, never the secret itself).
    let mut findings: Vec<SecretFinding> = Vec::new();
    for file in &planned {
        let Some(bytes) = &file.bytes else {
            continue;
        };
        // Non-UTF-8 content (binary assets) is scanned by the M134
        // archive inspector on ingest; the text gate reads text only.
        let Ok(text) = std::str::from_utf8(bytes) else {
            continue;
        };
        let label = file.path.to_string_lossy();
        findings.extend(health_secrets::scan_text(text, &label, &options.scan).findings);
    }
    if !findings.is_empty() {
        let mut findings_text = String::new();
        for finding in findings.iter().take(health_secrets::MAX_FINDINGS) {
            let finding = format!(
                "  - {} at {}:{} ({})\n",
                finding.rule_id, finding.path, finding.line, finding.preview
            );
            findings_text.push_str(&finding);
        }
        bail!(
            "E4002: secret gate blocked the apply (unconfirmed secret finding):\n{findings_text}"
        );
    }

    // Stage + commit (T3: an identical re-apply produces no new commit).
    run_git(&worktree_path, &["add", "-A"])?;
    let porcelain = run_git(&worktree_path, &["status", "--porcelain"])?;
    let committed = !porcelain.trim().is_empty();
    if committed {
        run_git(
            &worktree_path,
            &[
                "-c",
                "user.name=braid",
                "-c",
                "user.email=braid@contextbraid.local",
                "commit",
                "-m",
                &format!("chore(braid): apply artifact {short}"),
            ],
        )?;
    }
    let head = head_sha(&worktree_path)?;
    let stat = run_git(&worktree_path, &["diff", "--stat", &base_sha, "HEAD"])?;
    Ok(ApplyOutcome {
        branch,
        worktree_path,
        base_sha,
        head_sha: head,
        files_written,
        files_deleted,
        committed,
        diff_stat: truncate_preview(stat.trim()),
        reused,
    })
}

/// The apply branch name for a `(session_slug, short)` pair (the M141
/// patch flow resolves the same branch to read a reused worktree).
///
/// # Errors
///
/// [`anyhow::Error`] when either segment normalizes to empty.
pub(crate) fn apply_branch(session_slug: &str, short: &str) -> Result<String> {
    let session = branch_segment(session_slug);
    let short = branch_segment(short);
    if session.is_empty() || short.is_empty() {
        bail!("E3004: session slug or short id normalizes to an empty branch segment");
    }
    Ok(format!("{APPLY_BRANCH_PREFIX}/{session}/{short}"))
}

/// Creates the worktree through the M68 seam (the thin wrapper keeps the
/// pipeline's error context coherent).
fn create_worktree_with(
    repo_path: &Path,
    branch: &str,
    parent_dir: Option<&Path>,
) -> Result<PathBuf> {
    let info = create_worktree(repo_path, branch, parent_dir)?;
    Ok(info.path)
}

/// **A3** — full rollback: deletes the worktree and the branch, the
/// exact inverse of the two writes the pipeline made. The worktree is
/// removed with the dirty confirmation (an applied worktree is by
/// definition non-empty), and the branch delete is the hard `-D` (the
/// apply commits are authored artifacts; a rollback is explicit).
///
/// # Errors
///
/// [`anyhow::Error`] when the branch has no worktree or git refuses.
pub fn rollback_apply(repo_path: &Path, branch: &str) -> Result<crate::worktrees::RemovedWorktree> {
    let worktree = list_worktrees(repo_path)?
        .into_iter()
        .find(|w| !w.prunable && w.branch == branch)
        .ok_or_else(|| {
            anyhow::anyhow!("E3004: branch {branch} carries no worktree to roll back")
        })?;
    let removed = crate::worktrees::remove_worktree(repo_path, &worktree.path, true)?;
    run_git(repo_path, &["branch", "-D", branch])
        .with_context(|| format!("deleting branch {branch}"))?;
    Ok(removed)
}
