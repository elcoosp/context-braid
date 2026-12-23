//! M104 T2 acceptance tests (`docs/milestones/M104.md`) — the
//! appearance-aware chart integration over the real `GraphicsService`.
//!
//! Plan fidelity: the tests pin the milestone scope line **T2**: *"Retina/
//! dark-mode charts from the graphics service (M109, integrated when it
//! lands)"*. M109 landed the light/dark × @1x/@2x variants behind the
//! service seam, but the dashboard meta only ever rendered the light @1x
//! variant (`sparkline_png_path`), so dark-mode front-ends could not adopt
//! the integration their milestone claims. These tests pin that the meta
//! builders render **both** appearances through the real service and carry
//! the dark path additively (`sparkline_png_path_dark`) — an older client
//! keeps reading the light path, a newer one renders crisp in dark mode.

#![forbid(unsafe_code)]

use braid_git::status::{engine_git_meta, git_repo_stats};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Creates a committed repository under `dir` (workspace fixture pattern,
/// mirroring `tests/apply.rs`).
fn init_repo(dir: &Path) -> anyhow::Result<()> {
    fs::create_dir_all(dir)?;
    fs::write(dir.join("seed.txt"), "seed\n")?;
    let git = |args: &[&str]| -> anyhow::Result<()> {
        let out = Command::new("git").args(args).current_dir(dir).output()?;
        anyhow::ensure!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(())
    };
    git(&["init", "-b", "main"])?;
    git(&["config", "user.email", "ci@contextbraid.dev"])?;
    git(&["config", "user.name", "CI"])?;
    git(&["add", "."])?;
    git(&[
        "commit",
        "-m",
        "feat: seed",
        "--date",
        "2026-01-01T00:00:00Z",
    ])?;
    Ok(())
}

fn temp_repo() -> anyhow::Result<PathBuf> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("repo");
    init_repo(&path)?;
    // The tempdir guard drops the fixture directory, so leak the path the
    // way the other suites do via `into_path`-style ownership; the cache
    // lives under its own per-test tempdir instead.
    std::mem::forget(dir);
    Ok(path)
}

/// T2: `git_repo_stats` renders the light **and** the dark variant through
/// the M109 service — two distinct, existing cache files, so a dark-mode
/// front-end (the M104 cockpit) consumes a real dark chart, not a recolored
/// light one.
#[test]
fn meta_renders_both_appearance_variants() -> anyhow::Result<()> {
    let repo = temp_repo()?;
    let meta = git_repo_stats(&repo);
    assert!(
        !meta.sparkline_png_path.is_empty(),
        "light @1x chart rendered"
    );
    assert!(
        !meta.sparkline_png_path_dark.is_empty(),
        "dark @1x chart rendered (M104 T2)"
    );
    assert_ne!(
        meta.sparkline_png_path, meta.sparkline_png_path_dark,
        "the variants are distinct cache entries"
    );
    assert!(Path::new(&meta.sparkline_png_path).exists());
    assert!(Path::new(&meta.sparkline_png_path_dark).exists());
    Ok(())
}

/// T2: the engine-fed path (`engine_git_meta`) rides the same seam — the
/// authoritative facts override the counters, never the chart variants.
#[test]
fn engine_meta_renders_both_appearance_variants() -> anyhow::Result<()> {
    let repo = temp_repo()?;
    let state = braid_git::engine::RepoGitState::default();
    let meta = engine_git_meta(&repo, &state);
    assert!(!meta.sparkline_png_path.is_empty());
    assert!(!meta.sparkline_png_path_dark.is_empty());
    assert_ne!(meta.sparkline_png_path, meta.sparkline_png_path_dark);
    Ok(())
}
