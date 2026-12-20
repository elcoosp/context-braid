//! M195 T3 (`docs/milestones/M195.md`) — rebuild after history rewrites
//! via patch-id matching: `git diff-tree -p <commit> | git patch-id
//! --stable` under the scrubbed-env tier, the scan over `rev-list --all`
//! (bounded, INV-13) and the pure re-link matcher the CLI drives against
//! the store.
//!
//! Acceptance criterion pinned here (quote for plan-fidelity):
//!
//! > **A1.** "After a rebase, ledger entries are re-linked for >= 95 % of
//! > commits in tests."

use anyhow::{Context, Result, bail};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// The rebuild scan's default bound (INV-13; the CLI exposes the knob).
pub const DEFAULT_REBUILD_MAX_COMMITS: usize = 500;

/// One scanned commit's stable identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitPatchId {
    /// The commit sha the patch-id belongs to.
    pub commit: String,
    /// The `git patch-id --stable` of the commit's diff.
    pub patch_id: String,
}

/// One re-link candidate: the row keyed by `patch_id` follows its
/// commit to `new_commit_sha`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelinkCandidate {
    /// The stable patch-id (the ledger row's identity).
    pub patch_id: String,
    /// The rewritten commit sha the row moves to.
    pub new_commit_sha: String,
}

/// The rebuild report (A1's ratio = `relinked / total`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebuildReport {
    /// Commits scanned (bounded).
    pub scanned: usize,
    /// Rows the plan re-links.
    pub relinked: usize,
    /// Ledger rows the matcher considered.
    pub total: usize,
    /// The individual moves (the CLI lists them).
    pub candidates: Vec<RelinkCandidate>,
}

/// Runs one git command under the scrubbed-env tier (the publish.rs
/// convention: `env_clear` + the allowlist, `GIT_TERMINAL_PROMPT=0`, a
/// bounded deadline).
fn run_git(dir: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", std::env::var("HOME").unwrap_or_default())
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .with_context(|| format!("running git {args:?}"))?;
    if !output.status.success() {
        bail!(
            "E3004: git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Feeds `diff` to `git patch-id --stable` via stdin (the one git
/// command in the pipeline that reads its input; same scrub tier).
fn patch_id_of_diff(dir: &Path, diff: &str) -> Result<String> {
    let mut child = Command::new("git")
        .args(["patch-id", "--stable"])
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", std::env::var("HOME").unwrap_or_default())
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("running git patch-id")?;
    child
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!("E3004: git patch-id has no stdin"))?
        .write_all(diff.as_bytes())
        .context("feeding git patch-id")?;
    let output = child.wait_with_output().context("git patch-id output")?;
    if !output.status.success() {
        bail!(
            "E3004: git patch-id failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let line = String::from_utf8_lossy(&output.stdout);
    let patch_id = line
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string();
    if patch_id.is_empty() {
        bail!("E3004: git patch-id produced no identity for the diff");
    }
    Ok(patch_id)
}

/// Computes the stable patch-id of one commit (T3's identity: a rebase
/// or an amend keeps the diff, so the patch-id survives the rewrite).
///
/// # Errors
///
/// [`anyhow::Error`] for unknown commits and pipeline failures.
pub fn commit_patch_id(repo: &Path, commit: &str) -> Result<String> {
    let diff = run_git(repo, &["diff-tree", "-p", "--no-color", commit])?;
    patch_id_of_diff(repo, &diff)
}

/// Scans the repository's commits (bounded, INV-13) into their patch
/// identities — T3's rebuild input.
///
/// # Errors
///
/// [`anyhow::Error`] when git fails.
pub fn scan_patch_ids(repo: &Path, max_commits: usize) -> Result<Vec<CommitPatchId>> {
    let listing = run_git(
        repo,
        &["rev-list", "--all", "--max-count", &max_commits.to_string()],
    )?;
    let mut out = Vec::new();
    for commit in listing.lines().map(str::trim).filter(|c| !c.is_empty()) {
        // The `--all` walk includes empty marker commits (`--allow-empty`
        // base advances, merges); an empty commit carries no patch
        // identity by definition — `git diff-tree -p` prints nothing and
        // `git patch-id` returns no identity for it. Skip it instead of
        // failing the whole scan (INV-15: the honest state is "this
        // commit has no diff", not an error).
        let diff = run_git(repo, &["diff-tree", "-p", "--no-color", commit])?;
        if diff.trim().is_empty() {
            continue;
        }
        out.push(CommitPatchId {
            commit: commit.to_string(),
            patch_id: patch_id_of_diff(repo, &diff)?,
        });
    }
    Ok(out)
}

/// The pure re-link matcher (T3): every stored row whose patch-id
/// reappears at a *different* commit becomes a re-link candidate.
#[must_use]
pub fn relink_plan(
    stored: &[(String, String, String)],
    scan: &[CommitPatchId],
) -> Vec<RelinkCandidate> {
    let mut out = Vec::new();
    for (artifact_id, patch_id, commit_sha) in stored {
        // intentionally unused: keeps the tuple destructure readable (M29 T2)
        // intentionally unused: keeps the tuple destructure readable (M29 T2)
        let _ = artifact_id;
        if let Some(scanned) = scan
            .iter()
            .find(|candidate| &candidate.patch_id == patch_id)
            && &scanned.commit != commit_sha
        {
            out.push(RelinkCandidate {
                patch_id: patch_id.clone(),
                new_commit_sha: scanned.commit.clone(),
            });
        }
    }
    out
}
