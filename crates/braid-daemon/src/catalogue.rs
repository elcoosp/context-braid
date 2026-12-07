//! The repository catalogue (M66 T2/T3, `docs/milestones/M66.md`): the
//! durable mirror and the discovery-engine adapters.
//!
//! Split from `state.rs` by the M1 A3 source-file budget; the behaviour is
//! unchanged (an `impl DaemonState` block may live in any crate module).

use crate::state::DaemonState;
use anyhow::Result;
use braid_git::discovery::{DiscoveredRepo, RepoRoot};
use braid_model::BraidConfig;
use braid_store::{BraidStore, WriteOp};
use std::path::PathBuf;
use std::sync::Arc;

/// Injectable repository discovery seam (M66 T1, `docs/milestones/M66.md`):
/// production uses the `braid-git` discovery engine; tests substitute
/// scripted finders to prove that blocking work never runs under the state
/// write lock (H-026). Receives the expanded roots and pinned paths.
pub type RepoDiscovery =
    Arc<dyn Fn(&[RepoRoot], &[PathBuf]) -> Result<Vec<(String, PathBuf)>> + Send + Sync>;

/// Settings key holding the persisted repository catalogue (M66 T2), a JSON
/// array of [`DiscoveredRepo`] entries refreshed by `repo.list`,
/// `repo.add`/`repo.remove` and the root watcher.
pub const REPO_CATALOGUE_KEY: &str = "repo_catalogue";

/// Hard cap for the persisted catalogue (INV-13: bounded setting payloads).
pub const REPO_CATALOGUE_CAP: usize = 1024;

/// Maps the config's expanded roots onto the discovery engine's root shape
/// (M66 T1 wire-up; `braid-model` stays free of a `braid-git` dependency).
#[must_use]
pub fn config_roots(config: &BraidConfig) -> Vec<RepoRoot> {
    config
        .resolved_roots()
        .into_iter()
        .map(|spec| RepoRoot {
            path: spec.path,
            depth: spec.depth,
            ignore: spec.ignore,
        })
        .collect()
}

/// The production discovery adapter (M66 T1): runs the `braid-git`
/// discovery engine over the config's expanded roots and pinned repos and
/// returns the `(name, path)` pairs the dashboard consumes.
///
/// # Errors
///
/// Infallible in practice: the engine reports invalid inputs as issues, so
/// this only propagates the seam's own `Result` shape (H-026).
pub fn discover_pairs(roots: &[RepoRoot], pinned: &[PathBuf]) -> Result<Vec<(String, PathBuf)>> {
    Ok(braid_git::discovery::repo_pairs(roots, pinned))
}

impl DaemonState {
    /// Replaces the repository catalogue (M66 T2) and reports whether it
    /// changed; the durable mirror rides the caller's store batch (INV-13:
    /// the persisted catalogue is capped).
    pub fn record_catalogue(&mut self, repos: Vec<DiscoveredRepo>) -> bool {
        let mut next = repos;
        next.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.path.cmp(&b.path))
        });
        next.truncate(REPO_CATALOGUE_CAP);
        let next_json = serde_json::to_string(&next).unwrap_or_else(|_| "[]".to_string());
        let current_json =
            serde_json::to_string(&self.catalogue).unwrap_or_else(|_| "[]".to_string());
        let changed = next_json != current_json;
        if changed {
            self.catalogue = next;
        }
        changed
    }

    /// The catalogue mirror op for the current entries (M66 T2).
    #[must_use]
    pub fn catalogue_op(&self) -> WriteOp {
        WriteOp::SetSetting {
            key: REPO_CATALOGUE_KEY.to_string(),
            value: serde_json::to_string(&self.catalogue).unwrap_or_else(|_| "[]".to_string()),
        }
    }
}

/// Rehydrates the persisted catalogue from the store (M66 T2); a daemon
/// restart starts from the last-known catalogue even before the first scan.
///
/// # Errors
///
/// Returns an error when the store read fails or the persisted JSON is
/// malformed.
pub fn rehydrate_catalogue(state: &mut DaemonState, store: &dyn BraidStore) -> Result<()> {
    if let Some(raw) = store.get_setting(REPO_CATALOGUE_KEY)? {
        let entries: Vec<DiscoveredRepo> = serde_json::from_str(&raw)
            .map_err(|err| anyhow::anyhow!("parsing persisted repo catalogue: {err}"))?;
        state.catalogue = entries;
    }
    Ok(())
}

/// Merges the linked worktrees of every discovered repository into the
/// workspace list (M68 T1/A1): each worktree becomes its own
/// `(name, path)` entry so it gets its own alerts and actions. Read errors
/// and worktree-read failures degrade to the unmerged list (a repository
/// whose worktrees cannot be read still serves its dashboard entry).
pub(crate) fn merge_worktrees(repos: Vec<(String, PathBuf)>) -> Vec<(String, PathBuf)> {
    let mut seen: std::collections::HashSet<PathBuf> = repos
        .iter()
        .map(|(_, path)| std::fs::canonicalize(path).unwrap_or_else(|_| path.clone()))
        .collect();
    let mut merged = repos;
    for (_, repo_path) in merged.clone() {
        let Ok(worktrees) = braid_git::worktrees::list_worktrees(&repo_path) else {
            continue;
        };
        for worktree in worktrees
            .into_iter()
            .take(braid_git::worktrees::MAX_WORKTREES)
        {
            if worktree.is_main || worktree.prunable {
                continue;
            }
            let canonical =
                std::fs::canonicalize(&worktree.path).unwrap_or_else(|_| worktree.path.clone());
            if seen.insert(canonical) {
                merged.push((worktree.name, worktree.path));
            }
        }
    }
    merged.sort_by_key(|entry| entry.0.to_lowercase());
    merged
}
