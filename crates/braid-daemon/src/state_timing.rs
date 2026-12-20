//! The metrics-timed platform/git wrappers (M17 T1) — split from
//! `state.rs` for the M1 A3 source budget.

use crate::metrics;
use braid_git::engine::GitEngine;
use braid_git::git_repo_stats;

/// M17 T1: per-repo git status time ("git status time per repo", T1); the
/// `repo` label holds the workspace's own directory name, bounded by the
/// registry's label cap (INV-13).
#[must_use]
pub fn timed_git_repo_stats(
    repo_path: &std::path::Path,
    repo_name: &str,
) -> braid_git::GitRepoMeta {
    let started = std::time::Instant::now();
    let meta = git_repo_stats(repo_path);
    metrics::record_duration_ms(
        metrics::GIT_STATUS_MS,
        &[("repo", repo_name)],
        started.elapsed().as_secs_f64() * 1_000.0,
    );
    meta
}

/// M67 (`docs/milestones/M67.md`) T1: the production status read routes
/// through the watched [`GitEngine`] — an unchanged repository is a
/// fingerprint hit with no filesystem walk (A1); the M17 metric stays on
/// the same seam. A path the engine refuses (not a usable non-bare repo)
/// falls back to the legacy reader so the cockpit never loses its rows.
#[must_use]
pub fn timed_engine_git_meta(
    repo_path: &std::path::Path,
    repo_name: &str,
) -> braid_git::GitRepoMeta {
    let started = std::time::Instant::now();
    let meta = GitEngine::global().snapshot(repo_path).map_or_else(
        |_| git_repo_stats(repo_path),
        |state| braid_git::engine_git_meta(repo_path, &state),
    );
    metrics::record_duration_ms(
        metrics::GIT_STATUS_MS,
        &[("repo", repo_name)],
        started.elapsed().as_secs_f64() * 1_000.0,
    );
    meta
}

/// under the `ax.call_ms` metric (aggregate — no labels).
pub fn timed_list_editor_details(
    windows: &dyn braid_platform::WindowSystem,
    repos_root: &std::path::Path,
    favorite: &str,
) -> Vec<braid_platform::EditorWindowDetails> {
    let started = std::time::Instant::now();
    let listed = windows.editor_window_details(repos_root, favorite);
    crate::metrics::record_duration_ms(
        crate::metrics::AX_CALL_MS,
        &[],
        started.elapsed().as_secs_f64() * 1_000.0,
    );
    listed
}
