//! The M153 git plumbing (`docs/milestones/M153.md`): "Watch worktrees of
//! CLI sessions; snapshot changes at turn boundaries as artifacts (diff
//! against session base)."
//!
//! The daemon learns CLI turn boundaries through the ASP pipeline; this
//! module turns one boundary into a [`CliTurnSnapshot`] — the cumulative
//! patch from the session base to the current working tree, the commits
//! the agent made since that base (T2: "Link to commits created by
//! agents") and the counts the planner needs.
//!
//! ## Read-only by contract (A1)
//!
//! "A CLI agent session yields reviewable artifacts per turn **without
//! altering the working tree**." Every invocation here is a read-only git
//! command (`rev-parse`, `status`, `diff`, `rev-list`, `diff --no-index`);
//! untracked files ride `git diff --no-index` new-file diffs instead of an
//! `git add -N` pass, because intent-to-add entries would mutate the
//! user's index. The daemon-side worker layer lives in
//! `braid-daemon/src/cli_capture.rs`; this module is the plumbing both the
//! worker and the tests share.
//!
//! ## Limits (T3, INV-13)
//!
//! "Respect large/binary limits; avoid storing file contents beyond
//! patches": binary content rides `git diff --binary` (bin-diff, never
//! raw bytes), and the cumulative patch is capped at
//! [`DEFAULT_MAX_PATCH_BYTES`] — an over-cap snapshot is truncated with a
//! visible marker and flagged ([`CliTurnSnapshot::patch_truncated`]) so
//! the artifact never silently lies about its completeness.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};

/// The per-turn patch cap (T3): larger snapshots are truncated with the
/// [`TRUNCATION_MARKER`] marker instead of growing without bound.
pub const DEFAULT_MAX_PATCH_BYTES: usize = 8 * 1024 * 1024;

/// The line appended to a truncated patch (A3 honesty: the artifact shows
/// its own incompleteness).
pub const TRUNCATION_MARKER: &str =
    "\n-- braid: turn snapshot truncated at the configured capture cap --\n";

/// The hard timeout one git invocation may take (the worktree plumbing's
/// convention; a wedged repository must not wedge the worker).
const GIT_TIMEOUT: Duration = Duration::from_secs(30);

/// The capture limits (T3): the only knob is the patch byte cap; binary
/// and LFS content always ride `git diff --binary` encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureCaps {
    /// The cumulative patch cap in bytes.
    pub max_patch_bytes: usize,
}

impl Default for CaptureCaps {
    fn default() -> Self {
        Self {
            max_patch_bytes: DEFAULT_MAX_PATCH_BYTES,
        }
    }
}

/// One commit the agent made since the session base (T2: the commit link).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CommitRef {
    /// The full commit hash.
    pub sha: String,
    /// The first line of the commit message.
    pub subject: String,
}

/// One turn-boundary snapshot (T1): the cumulative patch against the
/// session base plus the agent's commits since that base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliTurnSnapshot {
    /// The repository (or linked worktree) the snapshot was taken in.
    pub repo: PathBuf,
    /// The session base the diff runs against (the anchor HEAD for the
    /// first capture of a session, provided base after that).
    pub base_sha: String,
    /// The HEAD at capture time.
    pub head_sha: String,
    /// The cumulative patch (`git diff --binary <base>` plus untracked
    /// new-file diffs), capped per [`CaptureCaps`].
    pub patch: Vec<u8>,
    /// The patch exceeded the cap and was truncated with the marker.
    pub patch_truncated: bool,
    /// Modified/deleted/staged tracked files (untracked counted apart).
    pub files_changed: usize,
    /// Untracked files appended as new-file diffs.
    pub untracked_files: usize,
    /// Commits between the base and HEAD, oldest first (T2).
    pub commits: Vec<CommitRef>,
}

impl CliTurnSnapshot {
    /// Whether the snapshot carries anything reviewable — an empty patch
    /// and no commits produce no artifact (honest empty state).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.patch.is_empty() && self.commits.is_empty()
    }
}

/// Resolves one repository's current HEAD (the anchoring read: the turn
/// base the next boundary diffs against).
///
/// # Errors
///
/// [`anyhow::Error`] when the path is not a usable repository.
pub fn head_sha(repo_path: &Path) -> Result<String> {
    git_text(repo_path, &["rev-parse", "HEAD"]).context("resolving the repository HEAD")
}

/// Snapshots one turn boundary: everything since `base_sha` (committed and
/// uncommitted) in one patch, plus the agent's commits since the base.
///
/// An empty `base_sha` anchors the session at the current HEAD — the diff
/// then covers only the uncommitted working tree, which is the correct
/// "session start" semantics for a first sighting. `Ok(None)` means the
/// tree carries nothing since the base (no patch, no commits).
///
/// # Errors
///
/// [`anyhow::Error`] when the path is not a usable repository, a git
/// invocation fails or times out, or `base_sha` does not resolve.
pub fn capture_turn(
    repo_path: &Path,
    base_sha: &str,
    caps: &CaptureCaps,
) -> Result<Option<CliTurnSnapshot>> {
    let head_sha =
        git_text(repo_path, &["rev-parse", "HEAD"]).context("resolving the session HEAD")?;
    let base = base_sha.trim();
    let base = if base.is_empty() {
        head_sha.clone()
    } else {
        // Fail loudly on an unresolvable base: an anchor that silently
        // degrades would produce patches against the wrong session start.
        git_text(repo_path, &["rev-parse", "--verify", "--quiet", base])
            .context("resolving the session base")?
    };

    // T1 status pass: tracked changes count and the untracked file list
    // (`-z --untracked-files=all` so directories expand to files).
    let status = git_bytes(
        repo_path,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )
    .context("reading the working-tree status")?;
    let (files_changed, untracked) = split_status(&status);
    if files_changed == 0 && untracked.is_empty() {
        // Still check the commits: a committed-only turn is reviewable too.
        let commits = commits_since(repo_path, &base, &head_sha)?;
        if commits.is_empty() {
            return Ok(None);
        }
    }

    let mut patch = git_bytes(repo_path, &["diff", "--binary", "--no-color", &base])
        .context("diffing the working tree against the session base")?;
    for file in &untracked {
        // Read-only new-file diff: `--no-index` against /dev/null yields the
        // canonical `new file mode` form without touching the index (A1).
        let out = git_bytes_raw(
            repo_path,
            &[
                "diff",
                "--binary",
                "--no-color",
                "--no-index",
                "--",
                "/dev/null",
                file,
            ],
        )?;
        // `diff --no-index` exits 1 when the files differ — content wins.
        if !out.is_empty() {
            patch.extend_from_slice(b"\n");
            patch.extend_from_slice(&out);
        }
    }
    let mut patch_truncated = false;
    if patch.len() > caps.max_patch_bytes {
        let cut = truncate_boundary(&patch, caps.max_patch_bytes);
        patch.truncate(cut);
        patch.extend_from_slice(TRUNCATION_MARKER.as_bytes());
        patch_truncated = true;
    }
    let commits = commits_since(repo_path, &base, &head_sha)?;
    let snapshot = CliTurnSnapshot {
        repo: repo_path.to_path_buf(),
        base_sha: base,
        head_sha,
        patch,
        patch_truncated,
        files_changed,
        untracked_files: untracked.len(),
        commits,
    };
    if snapshot.is_empty() {
        return Ok(None);
    }
    Ok(Some(snapshot))
}

/// Splits one `git status --porcelain=v1 -z` payload into the tracked
/// change count and the untracked file list (entries prefixed `?? `).
/// Rename/copy entries carry their original path in a second NUL field,
/// which is skipped so a rename counts once.
fn split_status(status: &[u8]) -> (usize, Vec<String>) {
    let mut files_changed = 0_usize;
    let mut untracked = Vec::new();
    let mut skip_original = false;
    for entry in String::from_utf8_lossy(status)
        .split('\0')
        .filter(|e| !e.is_empty())
    {
        if skip_original {
            skip_original = false; // the rename source field, not a change
            continue;
        }
        if let Some(file) = entry.strip_prefix("?? ") {
            untracked.push(file.to_string());
            continue;
        }
        // `XY <path>`: XY carries the staged/worktree status letters; a
        // rename or copy repeats the source path in the next NUL field.
        let status_letters = entry.get(..2).unwrap_or("");
        if status_letters.contains('R') || status_letters.contains('C') {
            skip_original = true;
        }
        files_changed += 1;
    }
    (files_changed, untracked)
}

/// The commits between the base and HEAD, oldest first, with subjects.
fn commits_since(repo_path: &Path, base: &str, head: &str) -> Result<Vec<CommitRef>> {
    if base == head {
        return Ok(Vec::new());
    }
    // `%x1f` (unit separator) frames sha and subject; the NUL-formatted
    // `-z` keeps subjects with embedded newlines from breaking the parse.
    let raw = git_bytes(
        repo_path,
        &[
            "log",
            "--reverse",
            "-z",
            "--format=%H%x1f%s",
            &format!("{base}..{head}"),
        ],
    )
    .context("listing the agent's commits since the session base")?;
    Ok(String::from_utf8_lossy(&raw)
        .split('\0')
        .filter(|entry| !entry.is_empty())
        .filter_map(|entry| {
            let (sha, subject) = entry.split_once('\u{1f}')?;
            Some(CommitRef {
                sha: sha.to_string(),
                subject: subject.to_string(),
            })
        })
        .collect())
}

/// The largest cut at or below `cap` that ends on a line boundary (a
/// truncated patch must not end mid-diff-line when a boundary exists).
fn truncate_boundary(patch: &[u8], cap: usize) -> usize {
    if cap >= patch.len() {
        return patch.len();
    }
    let mut cut = cap;
    while cut > 0 && patch[cut - 1] != b'\n' {
        cut -= 1;
    }
    cut.max(1)
}

/// One git invocation, stdout only, under [`GIT_TIMEOUT`]; non-zero exits
/// and timeouts become errors.
fn git_text(dir: &Path, args: &[&str]) -> Result<String> {
    let bytes = git_bytes(dir, args)?;
    String::from_utf8(bytes)
        .map(|text| text.trim().to_string())
        .map_err(|err| anyhow!("git output is not UTF-8: {err}"))
}

/// One git invocation, raw stdout, under [`GIT_TIMEOUT`]; non-zero exits
/// and timeouts become errors.
fn git_bytes(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let mut cmd = Command::new("git");
    cmd.args(args).current_dir(dir);
    let out = run_with_timeout(cmd).ok_or_else(|| anyhow!("git timed out"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        bail!(
            "git {} failed with {}",
            args.first().map_or("(?)", |name| *name),
            out.status
        )
    }
}

/// Like [`git_bytes`] but returns whatever stdout arrived regardless of
/// the exit status (`diff --no-index` exits 1 on difference, which is
/// content, not an error).
fn git_bytes_raw(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let mut cmd = Command::new("git");
    cmd.args(args).current_dir(dir);
    let out = run_with_timeout(cmd).ok_or_else(|| anyhow!("git timed out"))?;
    Ok(out.stdout)
}

/// The worktree plumbing's bounded runner (INV-01: no unbounded waits).
fn run_with_timeout(mut cmd: Command) -> Option<std::process::Output> {
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    let mut child = cmd.spawn().ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => return child.wait_with_output().ok(),
            Ok(None) => {
                if started.elapsed() >= GIT_TIMEOUT {
                    let _ = child.kill(); // best-effort teardown; not actionable.
                    // the reaped exit status of a killed child is not actionable (M29 T2)
                    // the reaped exit status of a killed child is not actionable (M29 T2)
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => return None,
        }
    }
}

#[cfg(test)]
#[path = "cli_capture_tests.rs"]
mod tests;
