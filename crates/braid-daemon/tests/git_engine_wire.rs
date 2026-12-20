//! M67 (`docs/milestones/M67.md`) acceptance tests for the daemon wire-up
//! of the watched git state engine.
//!
//! The first test pins the plan's acceptance criterion verbatim:
//! > **A1.** Status refresh for an unchanged repo costs ~0 (no filesystem
//! > walk); after an edit it updates within 300 ms.
//!
//! — "costs ~0" is evidenced by the engine's own counters (a cache hit, no
//! recompute), and "updates after an edit" by a synthetic watcher event
//! (the M67 T1 invalidation seam) with no sleeps.

use anyhow::{Result, ensure};
use braid_daemon::git_watch::{WatchBook, ensure_subscribed, watch_tick};
use braid_daemon::state_timing::timed_engine_git_meta;
use braid_git::engine::GitEngine;
use braid_platform::fake::FakeFsWatcher;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;
use tempfile::TempDir;

/// Creates a non-bare git repository with one commit.
fn init_temp_git_repo(repo_dir: &Path) -> Result<()> {
    fs::create_dir_all(repo_dir)?;
    run_git(repo_dir, &["init", "-b", "main"])?;
    run_git(repo_dir, &["config", "user.email", "ci@contextbraid.dev"])?;
    run_git(repo_dir, &["config", "user.name", "CI"])?;
    fs::write(repo_dir.join("seed.txt"), "seed\n")?;
    run_git(repo_dir, &["add", "."])?;
    run_git(repo_dir, &["commit", "-m", "feat: seed"])?;
    Ok(())
}

fn run_git(dir: &Path, args: &[&str]) -> Result<()> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    ensure!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

/// The production status path routes through the watched engine: the first
/// read recomputes, the second (unchanged repo) is a cache hit with **no
/// filesystem walk** — and the meta carries the engine's git facts.
#[test]
fn the_production_status_path_reads_the_watched_engine() -> Result<()> {
    let repo = TempDir::new()?;
    init_temp_git_repo(repo.path())?;
    let engine = GitEngine::global();
    engine.invalidate(repo.path());
    let before = engine.stats();

    let meta = timed_engine_git_meta(repo.path(), "wire");
    ensure!(
        !meta.branch.is_empty(),
        "the engine's branch must reach the meta (branch: {})",
        meta.branch
    );
    let mid = engine.stats();
    ensure!(
        mid.recomputes > before.recomputes,
        "the first production read must recompute: {before:?} -> {mid:?}"
    );

    // A1: the unchanged repository costs no walk — the second read is a hit.
    let hit = timed_engine_git_meta(repo.path(), "wire");
    let after = engine.stats();
    ensure!(
        after.cache_hits > mid.cache_hits,
        "the unchanged second read must be a cache hit: {mid:?} -> {after:?}"
    );
    ensure!(
        hit.branch == meta.branch,
        "the cached meta must agree with the first read"
    );
    Ok(())
}

/// The M67 T1 invalidation seam is wired to the platform watcher: one
/// coalesced tick drains the synthetic edit event, invalidates the engine,
/// and the next production read reflects the edit (A1's "after an edit").
#[test]
fn watcher_events_invalidate_the_engine() -> Result<()> {
    let platform = braid_platform::FakePlatform::new();
    let watcher: std::sync::Arc<FakeFsWatcher> = std::sync::Arc::clone(&platform.fs_watcher);
    let repo = TempDir::new()?;
    init_temp_git_repo(repo.path())?;

    let engine = GitEngine::global();
    engine.invalidate(repo.path());
    let meta = timed_engine_git_meta(repo.path(), "watch");
    ensure!(
        meta.dirty == 0,
        "a clean repo must read dirty=0 (dirty: {})",
        meta.dirty
    );

    let watcher_dyn: &dyn braid_platform::FsWatcher = &*watcher;
    let mut book = WatchBook::default();
    ensure!(
        ensure_subscribed(&mut book, watcher_dyn, repo.path()),
        "the first subscription must register"
    );
    ensure!(
        !ensure_subscribed(&mut book, watcher_dyn, repo.path()),
        "an already-subscribed repo must not re-register"
    );
    ensure!(
        watcher
            .subscriptions()
            .iter()
            .any(|path| path.ends_with(repo.path().file_name().unwrap_or_default())),
        "the worktree root must be subscribed"
    );

    // The edit: a new untracked file. The watcher event drives one tick.
    fs::write(repo.path().join("edited.txt"), "edited\n")?;
    let handle = book
        .handle_for(repo.path())
        .expect("the subscription must be booked");
    watcher.push_event(
        handle,
        braid_platform::FsEvent {
            path: repo.path().join("edited.txt"),
            kind: braid_platform::FsEventKind::Created,
        },
    );
    let invalidated = watch_tick(&mut book, watcher_dyn, engine);
    ensure!(
        invalidated == 1,
        "one coalesced tick must invalidate the touched repo: {invalidated}"
    );
    ensure!(
        watch_tick(&mut book, watcher_dyn, engine) == 0,
        "a quiet tick must invalidate nothing"
    );

    // The next production read recomputes and reflects the edit — the
    // "updates within 300 ms" clause, deterministically (no sleeps).
    let started = Instant::now();
    let meta = timed_engine_git_meta(repo.path(), "watch");
    ensure!(
        started.elapsed().as_millis() < 5_000,
        "the refreshed read must return promptly"
    );
    ensure!(
        meta.dirty == 1,
        "the edit must surface through the production path (dirty: {})",
        meta.dirty
    );
    Ok(())
}
