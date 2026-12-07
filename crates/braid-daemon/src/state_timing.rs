//! The metrics-timed platform/git wrappers (M17 T1) — split from
//! `state.rs` for the M1 A3 source budget.

use crate::metrics;
use braid_git::{GitRepoMeta, git_repo_stats};
use std::path::Path;

/// M17 T1: per-repo git status time ("git status time per repo", T1); the
/// `repo` label holds the workspace's own directory name, bounded by the
/// registry's label cap (INV-13).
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

/// under the `ax.call_ms` metric (aggregate — no labels).
pub fn timed_list_editor_windows(
    windows: &dyn braid_platform::WindowSystem,
    repos_root: &std::path::Path,
    favorite: &str,
) -> Vec<std::path::PathBuf> {
    let started = std::time::Instant::now();
    let listed = windows.list_editor_windows(repos_root, favorite);
    crate::metrics::record_duration_ms(
        crate::metrics::AX_CALL_MS,
        &[],
        started.elapsed().as_secs_f64() * 1_000.0,
    );
    listed
}
