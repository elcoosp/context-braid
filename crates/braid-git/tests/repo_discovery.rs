//! M66 (`docs/milestones/M66.md`) acceptance tests for the repository
//! discovery engine.
//!
//! The first test pins the plan's acceptance criterion verbatim:
//! > **A1.** A new user can add a root from the UI/CLI and see repos
//! > immediately; non-repo folders are never listed.
//!
//! Fixtures shell out to the `git` CLI (same convention as
//! `crates/braid-cli/tests/e2e_native_messaging_pipeline.rs`); everything
//! else runs through [`braid_git::discovery`].

use anyhow::{Context, Result, ensure};
use braid_git::discovery::{RepoRoot, discover, repo_pairs};
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

/// Creates a non-bare git repository with one commit at `repo_dir` (the
/// discovery engine must accept repositories in every state the cockpit can
/// encounter, including a fresh clone with no commits — covered by the bare
/// test's `git init --bare` counterpart).
fn init_temp_git_repo(repo_dir: &Path) -> Result<()> {
    std::fs::create_dir_all(repo_dir)?;
    run_git(repo_dir, &["init", "-b", "main"])?;
    run_git(repo_dir, &["config", "user.email", "ci@contextbraid.dev"])?;
    run_git(repo_dir, &["config", "user.name", "CI"])?;
    std::fs::write(repo_dir.join("README.md"), "# Demo Cockpit\n")?;
    run_git(repo_dir, &["add", "."])?;
    run_git(repo_dir, &["commit", "-m", "feat: initial commit"])?;
    Ok(())
}

fn run_git(dir: &Path, args: &[&str]) -> Result<()> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .with_context(|| format!("running git {args:?} in {}", dir.display()))?;
    ensure!(
        output.status.success(),
        "git {args:?} failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

fn names(report: &braid_git::discovery::DiscoveryReport) -> Vec<String> {
    report.repos.iter().map(|r| r.name.clone()).collect()
}

/// M66 A1 (pinned verbatim in the module docs): repos appear immediately,
/// non-repo folders are never listed.
#[test]
fn a1_non_repo_folders_are_never_listed() -> Result<()> {
    let root = TempDir::new()?;
    init_temp_git_repo(&root.path().join("alpha"))?;
    init_temp_git_repo(&root.path().join("beta"))?;
    // Non-repo folders: a plain directory and a dot-directory with junk.
    std::fs::create_dir_all(root.path().join("notes/scratch"))?;
    std::fs::write(root.path().join("notes/todo.txt"), "not a repo\n")?;
    std::fs::create_dir_all(root.path().join(".hidden/.git"))?;

    let report = discover(&[RepoRoot::new(root.path())], &[]);
    ensure!(
        names(&report) == ["alpha".to_string(), "beta".to_string()],
        "unexpected discovery result: {:?}",
        names(&report)
    );
    ensure!(
        report
            .repos
            .iter()
            .all(|r| r.path.join(".git").exists() && !r.pinned),
        "every listed repo must carry a real .git entry and not be pinned"
    );
    ensure!(
        report.issues.is_empty(),
        "a healthy tree must not report issues: {:?}",
        report.issues
    );
    Ok(())
}

/// M66 T1: explicit pinned repos are listed even when they live outside any
/// configured root.
#[test]
fn pinned_repos_are_included_outside_roots() -> Result<()> {
    let root = TempDir::new()?;
    let outside = TempDir::new()?;
    init_temp_git_repo(&root.path().join("inside"))?;
    init_temp_git_repo(&outside.path().join("outside"))?;

    let report = discover(
        &[RepoRoot::new(root.path())],
        &[outside.path().join("outside")],
    );
    ensure!(
        names(&report).contains(&"outside".to_string()),
        "the pinned repo outside the roots must be listed: {:?}",
        names(&report)
    );
    ensure!(
        names(&report).contains(&"inside".to_string()),
        "the root-discovered repo must be listed: {:?}",
        names(&report)
    );
    let outside_entry = report
        .repos
        .iter()
        .find(|r| r.name == "outside")
        .ok_or_else(|| anyhow::anyhow!("pinned entry missing"))?;
    ensure!(outside_entry.pinned, "pinned flag must be set");
    Ok(())
}

/// M66 T1/A1: a missing pinned repo is an issue entry, never a fatal error.
#[test]
fn missing_pinned_repos_are_reported_not_fatal() -> Result<()> {
    let root = TempDir::new()?;
    let report = discover(
        &[RepoRoot::new(root.path())],
        &[root.path().join("does-not-exist")],
    );
    ensure!(report.repos.is_empty());
    ensure!(
        report
            .issues
            .iter()
            .any(|i| i.path.ends_with("does-not-exist")),
        "the missing pinned repo must be reported: {:?}",
        report.issues
    );
    Ok(())
}

/// M66 T1: per-root depth limits bound the walk.
#[test]
fn per_root_depth_limits_apply() -> Result<()> {
    let root = TempDir::new()?;
    init_temp_git_repo(&root.path().join("deep/one/two/three"))?;

    let shallow = discover(
        &[RepoRoot {
            path: root.path().to_path_buf(),
            depth: Some(1),
            ignore: Vec::new(),
        }],
        &[],
    );
    ensure!(
        names(&shallow).is_empty(),
        "depth 1 must not reach a depth-4 repo: {:?}",
        names(&shallow)
    );

    let deep = discover(&[RepoRoot::new(root.path())], &[]);
    ensure!(
        names(&deep) == ["three".to_string()],
        "unbounded depth must find the nested repo: {:?}",
        names(&deep)
    );
    Ok(())
}

/// M66 T1: `.gitignore`-style ignore globs skip matching directories.
#[test]
fn ignore_globs_skip_matching_directories() -> Result<()> {
    let root = TempDir::new()?;
    init_temp_git_repo(&root.path().join("node_modules/ignored"))?;
    init_temp_git_repo(&root.path().join("vendor-cache/ignored"))?;
    init_temp_git_repo(&root.path().join("keepme/kept"))?;

    let report = discover(
        &[RepoRoot {
            path: root.path().to_path_buf(),
            depth: None,
            ignore: vec!["node_modules".to_string(), "vendor-*".to_string()],
        }],
        &[],
    );
    ensure!(
        names(&report) == ["kept".to_string()],
        "ignored subtrees must not contribute repos: {:?}",
        names(&report)
    );
    Ok(())
}

/// M66 T3: bare repositories are detected and ignored by default.
#[test]
fn bare_repositories_are_ignored_by_default() -> Result<()> {
    let root = TempDir::new()?;
    run_git(root.path(), &["init", "--bare", "bare.git"])?;
    init_temp_git_repo(&root.path().join("normal"))?;

    let report = discover(&[RepoRoot::new(root.path())], &[]);
    ensure!(
        names(&report) == ["normal".to_string()],
        "bare repos must not be listed: {:?}",
        names(&report)
    );
    ensure!(
        report.bare_skipped == 1,
        "the bare repo must be counted: {}",
        report.bare_skipped
    );
    Ok(())
}

/// M66 T4: symlink loops never hang or duplicate the scan.
#[test]
fn symlink_loops_are_never_followed() -> Result<()> {
    let root = TempDir::new()?;
    init_temp_git_repo(&root.path().join("inner"))?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.path(), root.path().join("loop"))?;

    let report = discover(&[RepoRoot::new(root.path())], &[]);
    ensure!(
        names(&report) == ["inner".to_string()],
        "the symlinked root must not be re-entered: {:?}",
        names(&report)
    );
    Ok(())
}

/// M66 T3: linked worktrees (a `.git` *file*) are discovered as repos.
#[test]
fn worktree_git_file_repos_are_discovered() -> Result<()> {
    let root = TempDir::new()?;
    let main = root.path().join("main");
    init_temp_git_repo(&main)?;
    let wt = root
        .path()
        .join("wt-main")
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("non-utf8 temp path"))?
        .to_string();
    run_git(&main, &["worktree", "add", &wt, "-b", "wt"])?;

    let report = discover(&[RepoRoot::new(root.path())], &[]);
    ensure!(
        names(&report).contains(&"wt-main".to_string())
            && names(&report).contains(&"main".to_string()),
        "both the main repo and its linked worktree must be listed: {:?}",
        names(&report)
    );
    Ok(())
}

/// M66 T4/A1: discovery is deterministic — sorted by name, deduplicated by
/// path even when roots overlap.
#[test]
fn results_are_sorted_and_deduplicated_across_overlapping_roots() -> Result<()> {
    let root = TempDir::new()?;
    init_temp_git_repo(&root.path().join("Zeta"))?;
    init_temp_git_repo(&root.path().join("alpha"))?;
    let nested_root = root.path().join("alpha");

    let report = discover(
        &[RepoRoot::new(root.path()), RepoRoot::new(&nested_root)],
        &[],
    );
    ensure!(
        names(&report) == ["alpha".to_string(), "Zeta".to_string()],
        "case-insensitive sort expected: {:?}",
        names(&report)
    );
    ensure!(
        report.repos.len() == 2,
        "alpha discovered twice (root + nested root) must deduplicate: {:?}",
        report.repos
    );
    Ok(())
}

/// M66 A1: the production scanner pair view keeps non-repos out and pinned
/// repos in, for the daemon's dashboard seam.
#[test]
fn repo_pairs_matches_the_report() -> Result<()> {
    let root = TempDir::new()?;
    let outside = TempDir::new()?;
    init_temp_git_repo(&root.path().join("beta"))?;
    std::fs::create_dir_all(root.path().join("plain"))?;
    init_temp_git_repo(&outside.path().join("pinned-one"))?;

    let pairs = repo_pairs(
        &[RepoRoot::new(root.path())],
        &[outside.path().join("pinned-one")],
    );
    ensure!(
        pairs
            == vec![
                ("beta".to_string(), root.path().join("beta")),
                ("pinned-one".to_string(), outside.path().join("pinned-one")),
            ],
        "pairs must be sorted by name and exclude non-repos: {pairs:?}"
    );
    Ok(())
}
