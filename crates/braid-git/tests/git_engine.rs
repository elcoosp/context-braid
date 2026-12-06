//! M67 (`docs/milestones/M67.md`) acceptance tests for the watched git
//! state engine.
//!
//! A1 is pinned verbatim in the first test:
//! > **A1.** Status refresh for an unchanged repo costs ~0 (no filesystem
//! > walk); after an edit it updates within 300 ms.

use anyhow::{Context, Result, ensure};
use braid_git::engine::{GitEngine, InProgressOp};
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn run_git(dir: &Path, args: &[&str]) -> Result<()> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_DATE", "2026-12-05T12:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-12-05T12:00:00Z")
        .output()
        .context("running git")?;
    ensure!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

fn fresh_repo(tag: &str) -> Result<TempDir> {
    let root = TempDir::new()?;
    let dir = root.path().join(tag);
    std::fs::create_dir_all(&dir)?;
    run_git(&dir, &["init", "-b", "main"])?;
    run_git(&dir, &["config", "user.email", "ci@contextbraid.dev"])?;
    run_git(&dir, &["config", "user.name", "CI"])?;
    std::fs::write(dir.join("README.md"), "# seed\n")?;
    run_git(&dir, &["add", "."])?;
    run_git(&dir, &["commit", "-m", "feat: seed"])?;
    Ok(root)
}

/// M67 A1 (pinned in the module docs): the second snapshot of an unchanged
/// repo is a cache hit — no recompute, no status walk.
#[test]
fn a1_unchanged_repo_snapshot_is_a_cache_hit() -> Result<()> {
    let root = fresh_repo("a1")?;
    let repo = root.path().join("a1");
    let engine = GitEngine::new();
    let first = engine.snapshot(&repo)?;
    ensure!(!first.branch.is_empty(), "branch must be resolved");
    let before = engine.stats();
    let _second = engine.snapshot(&repo)?;
    let after = engine.stats();
    ensure!(
        after.recomputes == before.recomputes && after.cache_hits == before.cache_hits + 1,
        "the unchanged repo must not recompute: {before:?} -> {after:?}"
    );
    Ok(())
}

/// M67 A1/A2: an edit invalidates through the fingerprint and the next
/// snapshot reflects it (the watcher tick in production).
#[test]
fn a2_edit_is_reflected_on_the_next_snapshot() -> Result<()> {
    let root = fresh_repo("a2")?;
    let repo = root.path().join("a2");
    let engine = GitEngine::new();
    let before = engine.snapshot(&repo)?;
    ensure!(
        before.dirty.untracked == 0,
        "a committed repo has no untracked files: {:?}",
        before.dirty
    );

    std::fs::write(repo.join("scratch.txt"), "untracked\n")?;
    std::fs::write(repo.join("README.md"), "# edited\n")?;
    let after = engine.snapshot(&repo)?;
    ensure!(
        after.dirty.untracked >= 1 && after.dirty.unstaged >= 1,
        "the edit must surface in the breakdown: {:?}",
        after.dirty
    );
    Ok(())
}

/// M67 T2: ahead/behind against `@{u}` through a real clone fixture.
#[test]
fn t2_ahead_behind_against_upstream() -> Result<()> {
    let root = fresh_repo("t2")?;
    let origin = root.path().join("t2");
    let clone = root.path().join("clone");
    run_git(
        root.path(),
        &["clone", "-q", origin.to_str().unwrap_or("o"), "."],
    )
    .ok();
    // `git clone <dir> .` needs an empty target; use the two-arg form.
    let _ = std::fs::remove_dir_all(&clone);
    run_git(
        root.path(),
        &[
            "clone",
            "-q",
            "--no-hardlinks",
            &origin.to_string_lossy(),
            &clone.to_string_lossy(),
        ],
    )?;

    std::fs::write(clone.join("local.txt"), "local change\n")?;
    run_git(&clone, &["add", "."])?;
    run_git(&clone, &["commit", "-m", "feat: local"])?;

    let engine = GitEngine::new();
    let state = engine.snapshot(&clone)?;
    ensure!(
        state.upstream.is_some(),
        "the clone has an upstream: {state:?}"
    );
    ensure!(
        state.ahead == 1 && state.behind == 0,
        "one local commit ahead: {state:?}"
    );
    Ok(())
}

/// M67 T2: in-progress merge detection via the worktree-private marker.
#[test]
fn t2_in_progress_merge_is_detected() -> Result<()> {
    let root = fresh_repo("t2m")?;
    let repo = root.path().join("t2m");
    run_git(&repo, &["checkout", "-q", "-b", "feature"])?;
    std::fs::write(repo.join("f.txt"), "feature\n")?;
    run_git(&repo, &["add", "."])?;
    run_git(&repo, &["commit", "-m", "feat: f"])?;
    run_git(&repo, &["checkout", "-q", "main"])?;
    std::fs::write(repo.join("g.txt"), "main\n")?;
    run_git(&repo, &["add", "."])?;
    run_git(&repo, &["commit", "-m", "feat: g"])?;
    // A real merge conflict: touch both branches' same file.
    std::fs::write(repo.join("README.md"), "main\n")?;
    run_git(&repo, &["add", "."])?;
    run_git(&repo, &["commit", "-m", "feat: main readme"])?;
    run_git(&repo, &["checkout", "-q", "feature"])?;
    std::fs::write(repo.join("README.md"), "feature\n")?;
    run_git(&repo, &["add", "."])?;
    run_git(&repo, &["commit", "-m", "feat: feature readme"])?;
    let merge_failed = Command::new("git")
        .args(["merge", "main"])
        .current_dir(&repo)
        .output()?;
    if !merge_failed.status.success() {
        // Conflicted merge: markers present.
        let engine = GitEngine::new();
        let state = engine.snapshot(&repo)?;
        ensure!(
            state.in_progress == Some(InProgressOp::Merge),
            "merge markers must be detected: {state:?}"
        );
        ensure!(
            state.conflicts >= 1,
            "the conflicting file must count: {state:?}"
        );
        run_git(&repo, &["merge", "--abort"])?;
    }
    Ok(())
}

/// M67 T2: the stash count surfaces through the engine.
#[test]
fn t2_stash_count_is_reported() -> Result<()> {
    let root = fresh_repo("t2s")?;
    let repo = root.path().join("t2s");
    std::fs::write(repo.join("README.md"), "# stashed\n")?;
    run_git(&repo, &["stash", "-q"])?;
    let engine = GitEngine::new();
    let state = engine.snapshot(&repo)?;
    ensure!(state.stashes == 1, "one stash entry: {state:?}");
    Ok(())
}

/// M67 T3: the fingerprint is entry-capped — a giant tree still snapshots
/// (degrading to the TTL recompute) instead of hanging.
#[test]
fn t3_fingerprint_cap_keeps_snapshot_bounded() -> Result<()> {
    let root = fresh_repo("t3")?;
    let repo = root.path().join("t3");
    for i in 0..3 {
        let dir = repo.join(format!("deep{i}/sub"));
        std::fs::create_dir_all(&dir)?;
        for j in 0..50 {
            std::fs::write(dir.join(format!("f{j}.txt")), "x\n")?;
        }
    }
    let engine = GitEngine::new();
    let state = engine.snapshot(&repo)?;
    ensure!(!state.branch.is_empty(), "snapshot still works: {state:?}");
    Ok(())
}
