//! Repository root watcher (M66 T2, `docs/milestones/M66.md`): a
//! poll-fingerprint loop — the same portable convention the M14
//! configuration watcher chose over an inotify/FSEvents dependency —
//! detects `.git` create/delete/rename inside the configured roots,
//! debounces bursts, runs one discovery pass off the actor and persists the
//! fresh catalogue. The catalogue change bumps the dashboard version, so
//! subscribers rebuild without a daemon restart (A2: "moving or cloning a
//! repo is reflected within 2 s without restart").

use crate::actors::daemon::RegistryHandle;
use crate::actors::supervisor::shutdown_signal;
use braid_git::discovery::RepoRoot;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tracing::debug;

/// Poll interval: cheap stat-based fingerprints, well inside the A2 2 s
/// budget.
pub const REPO_WATCH_POLL: Duration = Duration::from_millis(700);

/// Burst coalescing: one discovery pass per debounce window even when a
/// clone touches many directories at once.
pub const REPO_WATCH_DEBOUNCE: Duration = Duration::from_millis(250);

/// Depth the cheap fingerprint walks below each root (M66 T2 watches
/// "create/delete/rename of `.git`" — repo-level events live at the top
/// few levels; deeper churn is covered by the next change-triggered
/// discovery pass).
const FINGERPRINT_DEPTH: u32 = 3;

/// The outcome of one [`watch_tick`] comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickOutcome {
    /// The roots' fingerprint is unchanged.
    Quiet,
    /// Something under the roots changed — a discovery pass is due.
    Changed,
}

/// One watcher step (deterministic, testable without sleeps): computes the
/// roots' fingerprint, compares it against `last` and updates it in place.
#[must_use]
pub fn watch_tick(roots: &[RepoRoot], pinned: &[PathBuf], last: &mut Option<u64>) -> TickOutcome {
    let current = roots_fingerprint(roots, pinned);
    let outcome = if last.is_some_and(|seen| seen == current) {
        TickOutcome::Quiet
    } else {
        TickOutcome::Changed
    };
    *last = Some(current);
    outcome
}

/// Cheap stat-based fingerprint of the roots: directory names, kinds and
/// mtimes hashed to a depth of [`FINGERPRINT_DEPTH`] (no gix, no status —
/// INV-01 class work that never touches the actor loop).
#[must_use]
pub fn roots_fingerprint(roots: &[RepoRoot], pinned: &[PathBuf]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for root in roots {
        hash_dir(
            root.path.as_path(),
            0,
            root.depth.unwrap_or(FINGERPRINT_DEPTH),
            &mut hasher,
        );
    }
    for pinned_path in pinned {
        hash_dir(pinned_path, 1, 1, &mut hasher);
    }
    hasher.finish()
}

/// Hashes one directory's entry names/kinds/mtimes up to `remaining` depth.
fn hash_dir(dir: &Path, level: u32, max_depth: u32, hasher: &mut DefaultHasher) {
    if level > max_depth {
        return;
    }
    hasher.write(dir.to_string_lossy().as_bytes());
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut names: Vec<(String, bool, u64)> = Vec::new();
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let mtime = metadata
            .modified()
            .ok()
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0_u64, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        names.push((
            entry.file_name().to_string_lossy().into_owned(),
            metadata.is_dir(),
            mtime,
        ));
    }
    names.sort();
    for (name, is_dir, mtime) in &names {
        name.hash(hasher);
        is_dir.hash(hasher);
        mtime.hash(hasher);
        if *is_dir && level < max_depth {
            let child = dir.join(name);
            // `.git` internals are hashed shallowly — a branch switch or
            // commit lands through HEAD/index mtime changes.
            if name == ".git" {
                hash_dir(&child, level + 1, level + 1, hasher);
            } else {
                hash_dir(&child, level + 1, max_depth, hasher);
            }
        }
    }
}

/// Runs the watcher loop until `shutdown` fires: fingerprint the roots,
/// debounce, run one discovery pass off the actor and persist the fresh
/// catalogue (M66 T2).
pub async fn repo_watch_loop(
    registry: RegistryHandle,
    poll: Duration,
    debounce: Duration,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    let mut timer = tokio::time::interval(poll);
    timer.tick().await; // the first tick completes immediately
    let mut last: Option<u64> = None;
    loop {
        tokio::select! {
            () = shutdown_signal(&mut shutdown) => {
                debug!("repo watcher draining on shutdown");
                return;
            }
            _ = timer.tick() => {
                let inputs = match registry.discovery_inputs().await {
                    Ok(inputs) => inputs,
                    Err(err) => {
                        debug!(%err, "repo watcher: registry unreachable");
                        return;
                    }
                };
                if watch_tick(&inputs.roots, &inputs.pinned, &mut last) == TickOutcome::Quiet {
                    continue;
                }
                // Debounce the burst, then take one consistent discovery pass.
                tokio::time::sleep(debounce).await;
                let repos = tokio::task::spawn_blocking(move || {
                    // M66 T1: the auto sources resolve in the same blocking
                    // pass, then validate through the engine's auto stage.
                    let auto = inputs
                        .auto
                        .as_ref()
                        .map_or_else(Vec::new, braid_git::auto_detect::candidate_paths);
                    braid_git::discovery::discover_from(&inputs.roots, &inputs.pinned, &auto).repos
                })
                .await
                .unwrap_or_default();
                match registry.record_catalogue(repos).await {
                    Ok(true) => debug!("repo catalogue refreshed after a root change"),
                    Ok(false) => {}
                    Err(err) => debug!(%err, "repo watcher: catalogue record failed"),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{TickOutcome, watch_tick};
    use anyhow::Result;
    use braid_git::discovery::RepoRoot;
    use tempfile::TempDir;

    /// A create inside a watched root flips the tick to `Changed`; a no-op
    /// tick afterwards stays `Quiet` (the debounced rescan has already run).
    #[test]
    fn watch_tick_flags_root_changes_then_goes_quiet() -> Result<()> {
        let root = TempDir::new()?;
        let roots = [RepoRoot::new(root.path())];
        let mut last = None;

        // The very first tick always reports Changed (no baseline yet) — the
        // loop's initial catalogue refresh.
        assert_eq!(watch_tick(&roots, &[], &mut last), TickOutcome::Changed);
        assert_eq!(watch_tick(&roots, &[], &mut last), TickOutcome::Quiet);

        // Cloning a repo into the root flips the fingerprint.
        let repo_dir = root.path().join("fresh");
        std::fs::create_dir_all(&repo_dir)?;
        gix::init(&repo_dir)?;
        assert_eq!(watch_tick(&roots, &[], &mut last), TickOutcome::Changed);
        Ok(())
    }
}
