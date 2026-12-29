//! M68 (`docs/milestones/M68.md`) — worktrees as first-class workspaces: the
//! `braid_git::worktrees` service seam.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M68 T1** — "List, create, prune and open worktrees (`git worktree`),
//!   name them predictably (`<repo>-<branch>`,)" (naming + list + create +
//!   prune tests)
//! - **M68 T4** — "Safety: refuse deleting dirty worktrees; show
//!   confirmations." (the `E4002` refusal + `confirm_dirty` flag tests)
//! - **M68 A2** — "Creating and pruning worktrees through the UI is
//!   round-trip safe (tests on fixture repos)." (the round-trip tests)
//!
//! The workspace convention applies: fixtures are real `git` CLI
//! repositories, and `git worktree list --porcelain` is the cross-check
//! oracle so the native metadata reader never drifts from git itself.

use braid_git::worktrees::{
    WorktreeInfo, classify_worktree, create_worktree, list_worktrees, prune_stale, remove_worktree,
    worktree_name,
};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, ensure};

/// Creates a committed repository under `dir` (workspace fixture pattern).
fn init_repo(dir: &Path) -> Result<()> {
    fs_create(dir)?;
    fs_write(dir.join("seed.txt"), "seed\n")?;
    let steps: [&[&str]; 5] = [
        &["init", "-b", "main"],
        &["config", "user.email", "ci@contextbraid.dev"],
        &["config", "user.name", "CI"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
    ];
    for args in steps {
        let out = Command::new("git").args(args).current_dir(dir).output()?;
        ensure!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

fn fs_create(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    Ok(())
}

fn fs_write(path: PathBuf, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, content)?;
    Ok(())
}

/// The branch names `git worktree list --porcelain` reports for `repo`.
fn porcelain_branches(repo: &Path) -> Vec<String> {
    let Ok(out) = Command::new("git")
        .args(["worktree", "list", "--porcelain"])
        .current_dir(repo)
        .output()
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .filter_map(|l| l.strip_prefix("branch refs/heads/"))
        .map(str::to_string)
        .collect()
}

/// M68 T1: "name them predictably (`<repo>-<branch>`)".
#[test]
fn worktree_name_is_predictable_repo_branch() -> Result<()> {
    ensure!(
        worktree_name("oxide-core", "feat/one") == "oxide-core-feat-one",
        "slash becomes a dash in the predictable name"
    );
    ensure!(
        worktree_name("oxide-core", "main") == "oxide-core-main",
        "a plain branch keeps the <repo>-<branch> shape"
    );
    ensure!(
        !worktree_name("demo", "..weird branch..").contains(' '),
        "spaces never reach the directory name"
    );
    ensure!(
        !worktree_name("demo", "..weird branch..").contains(".."),
        "dot-dot never reaches the directory name"
    );
    Ok(())
}

/// M68 T1/A2: create then list round-trips; the native reader agrees with
/// `git worktree list --porcelain`.
#[test]
fn create_then_list_round_trip_is_safe() -> Result<()> {
    let root = tempfile::tempdir()?;
    let repo = root.path().join("oxide-core");
    init_repo(&repo)?;

    let first = create_worktree(&repo, "feat/one", None)?;
    ensure!(
        !first.is_main && first.branch == "feat/one",
        "the created worktree reports its branch: {first:?}"
    );
    ensure!(
        first.path.join(".git").is_file(),
        "a linked worktree carries a .git file"
    );

    let worktrees = list_worktrees(&repo)?;
    ensure!(
        worktrees.len() == 2,
        "main + one linked worktree are listed: {worktrees:?}"
    );
    let main = worktrees
        .iter()
        .find(|w: &&WorktreeInfo| w.is_main)
        .ok_or_else(|| anyhow::anyhow!("the main worktree must be listed"))?;
    ensure!(main.branch == "main", "main worktree on main: {main:?}");
    ensure!(
        worktrees.iter().any(|w| w.branch == "feat/one"),
        "the linked worktree is listed with its branch: {worktrees:?}"
    );

    let oracle = porcelain_branches(&repo);
    ensure!(
        oracle.contains(&"feat/one".to_string()) && oracle.contains(&"main".to_string()),
        "git agrees the branches are checked out: {oracle:?}"
    );
    Ok(())
}

/// M68 T1: prune cleans metadata whose working tree vanished (A2 round-trip
/// safety: a vanished worktree never lingers in the list).
#[test]
fn prune_stale_metadata_cleans_vanished_worktrees() -> Result<()> {
    let root = tempfile::tempdir()?;
    let repo = root.path().join("oxide-core");
    init_repo(&repo)?;
    let created = create_worktree(&repo, "feat/gone", None)?;
    std::fs::remove_dir_all(&created.path)?;

    let pruned = prune_stale(&repo)?;
    ensure!(pruned >= 1, "the vanished worktree is pruned: {pruned}");
    let worktrees = list_worktrees(&repo)?;
    ensure!(
        worktrees.iter().all(|w| w.branch != "feat/gone"),
        "the stale entry leaves the list: {worktrees:?}"
    );
    Ok(())
}

/// M68 T4: "refuse deleting dirty worktrees" — an unconfirmed removal of a
/// dirty worktree fails with the coded state conflict (`E4002`), and the
/// worktree survives.
#[test]
fn remove_refuses_dirty_worktree_without_confirmation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let repo = root.path().join("oxide-core");
    init_repo(&repo)?;
    let created = create_worktree(&repo, "feat/dirty", None)?;
    fs_write(created.path.join("agent.patch"), "uncommitted work")?;

    let err = remove_worktree(&repo, &created.path, false)
        .err()
        .ok_or_else(|| anyhow::anyhow!("a dirty removal must be refused"))?;
    ensure!(
        err.to_string().contains("E4002"),
        "the refusal carries the coded state conflict: {err}"
    );
    ensure!(
        created.path.exists(),
        "a refused removal never touches the worktree"
    );
    Ok(())
}

/// M68 T4/A2: with the explicit confirmation the removal proceeds, and
/// re-creating the same predictable name works afterwards (round-trip).
#[test]
fn remove_with_confirmation_round_trips() -> Result<()> {
    let root = tempfile::tempdir()?;
    let repo = root.path().join("oxide-core");
    init_repo(&repo)?;
    let created = create_worktree(&repo, "feat/one", None)?;
    fs_write(created.path.join("agent.patch"), "uncommitted work")?;

    let removed = remove_worktree(&repo, &created.path, true)?;
    ensure!(removed.removed, "the confirmed removal succeeds");
    ensure!(
        !created.path.exists(),
        "the worktree directory is gone after a confirmed removal"
    );
    ensure!(
        !porcelain_branches(&repo).contains(&"feat/one".to_string()),
        "git no longer has the worktree checked out"
    );

    let recreated = create_worktree(&repo, "feat/one", None)?;
    ensure!(
        recreated.path == created.path,
        "the predictable name is reusable after removal (round-trip)"
    );
    Ok(())
}

/// M68 T1/A1: a linked worktree classifies back to its parent repository and
/// branch — the relation the dashboard workspace grouping consumes; the main
/// repository classifies as `None`.
#[test]
fn classify_maps_worktree_to_parent_repo_and_branch() -> Result<()> {
    let root = tempfile::tempdir()?;
    let repo = root.path().join("oxide-core");
    init_repo(&repo)?;
    let created = create_worktree(&repo, "feat/two", None)?;

    let parent = classify_worktree(&created.path)
        .ok_or_else(|| anyhow::anyhow!("a linked worktree maps to its parent"))?;
    ensure!(
        parent.repo_path == repo.canonicalize()?,
        "the parent is the main repository: {parent:?}"
    );
    ensure!(
        parent.branch == "feat/two",
        "the worktree branch travels with the relation: {parent:?}"
    );
    ensure!(
        classify_worktree(&repo).is_none(),
        "the main repository is not itself a linked worktree"
    );
    Ok(())
}

/// M68 T1: list reports detached HEADs and prunable (vanished) entries
/// honestly instead of guessing (INV-15: honest state).
#[test]
fn list_reports_detached_and_prunable_entries() -> Result<()> {
    let root = tempfile::tempdir()?;
    let repo = root.path().join("oxide-core");
    init_repo(&repo)?;
    let detached_wt = create_worktree(&repo, "feat/detach", None)?;
    let gone_wt = create_worktree(&repo, "feat/gone", None)?;
    let out = Command::new("git")
        .args(["checkout", "--detach", "HEAD"])
        .current_dir(&detached_wt.path)
        .output()?;
    ensure!(
        out.status.success(),
        "detach failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let worktrees = list_worktrees(&repo)?;
    let detached = worktrees
        .iter()
        .find(|w| w.path == detached_wt.path)
        .ok_or_else(|| anyhow::anyhow!("the detached worktree is listed: {worktrees:?}"))?;
    ensure!(
        detached.detached && detached.branch.is_empty(),
        "a detached HEAD is reported as detached: {detached:?}"
    );

    std::fs::remove_dir_all(&gone_wt.path)?;
    let worktrees = list_worktrees(&repo)?;
    let stale = worktrees
        .iter()
        .find(|w| w.branch == "feat/gone")
        .ok_or_else(|| anyhow::anyhow!("the vanished worktree is still listed"))?;
    ensure!(
        stale.prunable,
        "a vanished entry is flagged prunable (honest state): {stale:?}"
    );
    Ok(())
}
