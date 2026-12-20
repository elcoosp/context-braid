//! The watched-engine invalidation worker (M67 T1, `docs/milestones/M67.md`):
//! subscribes the platform [`FsWatcher`] to every catalogue repository's
//! worktree and `.git` directory, drains the events once per tick
//! (coalescing — many events, one invalidation per repo), and drops the
//! [`GitEngine`]'s cached state for the touched path. The next production
//! read (`state_timing::timed_engine_git_meta`) then recomputes — A1's
//! "after an edit it updates" without any sleep-based test.
//!
//! Deterministic core: `ensure_subscribed` and `watch_tick` are pure
//! functions over the book, the watcher and the engine; the async loop only
//! ticks them.

use braid_git::engine::GitEngine;
use braid_platform::{FsWatcher, WatcherHandle};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tracing::debug;

/// The poll cadence of the invalidation loop — the engine's fingerprint
/// check already bounds staleness (M66's 700 ms convention); the watcher
/// only needs to drain sooner than a user notices.
pub const GIT_WATCH_POLL: Duration = Duration::from_millis(400);

/// Booked subscriptions: repo root → watcher handle. Bounded by the
/// catalogue cap (M66's `REPO_CATALOGUE_CAP`); a dropped repo's handle is
/// simply never drained again (the platform watcher drops it with the
/// handle's owner — INV-13: no unbounded subscription growth).
#[derive(Default)]
pub struct WatchBook {
    handles: HashMap<PathBuf, WatcherHandle>,
}

/// Subscribes one repository (worktree root plus its `.git` directory —
/// HEAD/refs/index changes live there, M67 T1). Returns whether a new
/// subscription was registered (`false` = already booked).
pub fn ensure_subscribed(book: &mut WatchBook, watcher: &dyn FsWatcher, repo_path: &Path) -> bool {
    if book.handles.contains_key(repo_path) {
        return false;
    }
    let Ok(handle) = watcher.watch(repo_path) else {
        debug!(path = %repo_path.display(), "git watch: worktree subscription failed");
        return false;
    };
    let git_dir = repo_path.join(".git");
    if git_dir.exists()
        && let Err(err) = watcher.watch(&git_dir)
    {
        debug!(%err, path = %repo_path.display(), "git watch: .git subscription failed");
    }
    book.handles.insert(repo_path.to_path_buf(), handle);
    true
}

/// One deterministic invalidation step: drains every booked handle,
/// coalesces the events per repo (one invalidation per repo regardless of
/// event count) and reports how many repos were invalidated.
#[must_use]
pub fn watch_tick(book: &mut WatchBook, watcher: &dyn FsWatcher, engine: &GitEngine) -> usize {
    let mut invalidated = 0;
    let paths: Vec<PathBuf> = book.handles.keys().cloned().collect();
    for path in paths {
        let Some(handle) = book.handle_for(&path) else {
            continue;
        };
        let events = watcher.take_events(handle);
        if events.is_empty() {
            continue;
        }
        engine.invalidate(&path);
        invalidated += 1;
        debug!(
            count = events.len(),
            path = %path.display(),
            "git watch: coalesced events invalidate the engine"
        );
    }
    invalidated
}

impl WatchBook {
    /// The booked handle for one repository path.
    #[must_use]
    pub fn handle_for(&self, repo_path: &Path) -> Option<&WatcherHandle> {
        self.handles.get(repo_path)
    }

    /// The currently booked repository paths (bounded, for tests and
    /// observability).
    #[must_use]
    pub fn booked(&self) -> Vec<PathBuf> {
        self.handles.keys().cloned().collect()
    }
}

/// The invalidation worker (spawned next to the M66 root watcher in
/// `server.rs`): subscribes every catalogue repository once, then drains
/// and coalesces events per tick. Shutdown follows the supervised
/// shutdown watch, matching the other workers.
pub async fn git_watch_loop(
    registry: crate::actors::daemon::RegistryHandle,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    // The watcher rides the registry's platform bundle — the same instance
    // the daemon's state holds, so scripted tests inject through it.
    let watcher = registry.platform.fs_watcher.clone();
    let engine = GitEngine::global();
    let mut book = WatchBook::default();
    let mut timer = tokio::time::interval(GIT_WATCH_POLL);
    timer.tick().await; // the first tick completes immediately
    loop {
        tokio::select! {
            _ = timer.tick() => {}
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    return;
                }
            }
        }
        // Subscribe to any repository the catalogue gained; a vanished
        // repo's handle stays booked but drains nothing (bounded set).
        if let Ok(repos) = registry.catalogue().await {
            for repo in &repos {
                ensure_subscribed(&mut book, watcher.as_ref(), &repo.path);
            }
        }
        let _touched = watch_tick(&mut book, watcher.as_ref(), engine);
    }
}
