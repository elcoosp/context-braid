//! The M144 undo seam (`docs/milestones/M144.md`): "one-click revert
//! (delete branch/worktree, reset to base) with safety checks."
//!
//! The apply pipeline (M140) touches only the isolated worktree of
//! `braid/<session>/<short>` — the user's checkout is never written
//! (M140 A1) — so the exact inverse is: remove the worktree, delete the
//! branch. [`undo_apply`] runs that inverse behind the safety checks:
//! a configured protected branch refuses (naming the branch), a
//! worktree carrying uncommitted work refuses unless confirmed (the
//! user's edits are never silently destroyed, INV-12), and a missing
//! worktree is a typed refusal (INV-15). Every undo must be recorded
//! through the store's ledger seam (`ArtifactService::mark_undone`,
//! T1's audit trail).
//!
//! INV-01: the git work is blocking subprocess IO — async callers wrap
//! it in `spawn_blocking`.

use crate::worktrees::list_worktrees;
use anyhow::{Context, Result, bail};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

/// The hard deadline one `git` subprocess may take (the M82 convention).
const GIT_TIMEOUT: Duration = Duration::from_secs(60);

/// The undo configuration (T1 "with safety checks").
#[derive(Debug, Clone, Default)]
pub struct UndoOptions {
    /// The configured protected branches: an undo of one of them
    /// refuses (INV-12: destructive operations need the explicit gate).
    pub protected_branches: Vec<String>,
    /// Confirm the undo of a worktree carrying uncommitted work (the
    /// confirmation prompt is the caller's responsibility, INV-12).
    pub confirm_dirty: bool,
}

/// The undo outcome (T1): what was reverted and what the base was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoOutcome {
    /// The branch that was removed.
    pub branch: String,
    /// The base commit the branch split from (the restored state).
    pub base_sha: String,
    /// Whether the worktree was removed (it always is — the check is
    /// the honest report the UI renders).
    pub worktree_removed: bool,
}

/// **T1** — the one-click revert with safety checks. Deletes the
/// artifact branch's worktree and the branch itself (the exact inverse
/// of the apply pipeline's two writes).
///
/// # Errors
///
/// Actionable refusals per T1: a protected branch (naming it), a dirty
/// worktree without [`UndoOptions::confirm_dirty`], and a missing
/// worktree. [`anyhow::Error`] wraps git failures with context.
pub fn undo_apply(repo_path: &Path, branch: &str, options: &UndoOptions) -> Result<UndoOutcome> {
    if options.protected_branches.iter().any(|name| name == branch) {
        bail!(
            "refusing to undo the protected branch {branch} — remove it from the protected list or reconfigure before reverting"
        );
    }
    let worktree = list_worktrees(repo_path)?
        .into_iter()
        .find(|info| !info.prunable && info.branch == branch)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "E3004: branch {branch} carries no worktree to undo — it was never applied (or already reverted)"
            )
        })?;
    let porcelain = run_git(&worktree.path, &["status", "--porcelain"])?;
    if !porcelain.trim().is_empty() && !options.confirm_dirty {
        bail!(
            "the worktree {} carries uncommitted work — confirm the undo to discard it (INV-12: nothing is silently destroyed)",
            worktree.path.display()
        );
    }
    let base_sha = run_git(repo_path, &["merge-base", "HEAD", branch])
        .with_context(|| format!("resolving the base of {branch}"))?
        .trim()
        .to_string();
    crate::apply::rollback_apply(repo_path, branch)
        .with_context(|| format!("reverting {branch}"))?;
    Ok(UndoOutcome {
        branch: branch.to_string(),
        base_sha,
        worktree_removed: true,
    })
}

/// The scrubbed, deadline-bounded runner (the M82/M142 tier).
fn run_git(dir: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear();
    for kept in ["PATH", "HOME", "TMPDIR", "LANG", "LC_ALL"] {
        if let Ok(value) = std::env::var(kept) {
            cmd.env(kept, value);
        }
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    let mut child = cmd.spawn()?;
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if started.elapsed() >= GIT_TIMEOUT {
                    // best-effort teardown: the child is being killed on timeout, an error here is not actionable (M29 T2)
                    let _ = child.kill();
                    // the reaped exit status of a killed child is not actionable (M29 T2)
                    let _ = child.wait();
                    bail!("git {args:?} exceeded the {GIT_TIMEOUT:?} deadline");
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(err) => bail!("git {args:?} failed to run: {err}"),
        }
    }
    let output = child.wait_with_output()?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if !output.status.success() {
        bail!("git {args:?} failed: {stderr}");
    }
    Ok(stdout)
}
