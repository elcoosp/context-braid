//! M53 T2 — mapping cwd → repo (git root): the resolver half of
//! "Launching `claude`, `codex`, `gemini` or `aider` in a repo directory
//! produces a session mapped to that repo within 2 s" (`docs/milestones/M53.md` A1).

use braid_model::discovery::git_root_containing;
use std::fs;
use tempfile::tempdir;

#[test]
fn finds_the_git_root_from_nested_directories() -> anyhow::Result<()> {
    let repo = tempdir()?;
    fs::create_dir(repo.path().join(".git"))?;
    let deep = repo.path().join("crates").join("engine").join("src");
    fs::create_dir_all(&deep)?;

    let root = git_root_containing(&deep);
    assert!(root.is_some(), "the repo root must be found");
    let Some(root) = root else {
        return Ok(());
    };
    assert_eq!(root.as_path(), repo.path());

    // The root itself also resolves.
    assert_eq!(
        git_root_containing(repo.path()).as_deref(),
        Some(repo.path())
    );
    Ok(())
}

#[test]
fn respects_worktree_style_git_files() -> anyhow::Result<()> {
    let repo = tempdir()?;
    // A `.git` *file* (not dir) marks a linked worktree; still a repo root.
    fs::write(
        repo.path().join(".git"),
        "gitdir: /elsewhere/worktrees/demo\n",
    )?;
    assert_eq!(
        git_root_containing(repo.path()).as_deref(),
        Some(repo.path())
    );
    Ok(())
}

#[test]
fn returns_none_outside_any_repository() -> anyhow::Result<()> {
    let outside = tempdir()?;
    let nested = outside.path().join("plain").join("dir");
    fs::create_dir_all(&nested)?;
    assert_eq!(git_root_containing(&nested), None);
    Ok(())
}

#[test]
fn resolves_the_nearest_root_not_an_ancestor_repo() -> anyhow::Result<()> {
    let outer = tempdir()?;
    fs::create_dir(outer.path().join(".git"))?;
    let inner = outer.path().join("vendor").join("lib");
    fs::create_dir_all(inner.join(".git"))?;

    let root = git_root_containing(&inner);
    assert!(root.is_some(), "nested repo must resolve");
    let Some(root) = root else {
        return Ok(());
    };
    assert_eq!(
        root.as_path(),
        inner.as_path(),
        "the nearest .git wins (submodule/worktree semantics, M87 groundwork)"
    );
    Ok(())
}

/// M68 T1 (`docs/milestones/M68.md`) — "relate them to sessions and
/// artifacts": a cwd inside a real linked worktree resolves to that
/// worktree's root, never to the parent repository, so agent sessions
/// reported from a worktree bind to the worktree workspace (each worktree is
/// its own workspace; A1).
#[test]
fn resolves_a_real_linked_worktree_to_the_worktree_root() -> anyhow::Result<()> {
    use std::process::Command;
    let root = tempdir()?;
    let repo = root.path().join("repo");
    fs::create_dir_all(&repo)?;
    fs::write(repo.join("seed.txt"), "seed\n")?;
    let steps: [&[&str]; 5] = [
        &["init", "-b", "main"],
        &["config", "user.email", "ci@contextbraid.dev"],
        &["config", "user.name", "CI"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
    ];
    for args in steps {
        let out = Command::new("git").args(args).current_dir(&repo).output()?;
        assert!(out.status.success(), "git {args:?} must succeed");
    }
    let worktree = root.path().join("repo-feat-one");
    let out = Command::new("git")
        .args(["worktree", "add", "-b", "feat/one"])
        .arg(&worktree)
        .current_dir(&repo)
        .output()?;
    assert!(
        out.status.success(),
        "git worktree add must succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let deep = worktree.join("src");
    fs::create_dir_all(&deep)?;
    let Some(resolved) = git_root_containing(&deep) else {
        anyhow::bail!("a worktree cwd must resolve to a git root");
    };
    assert_eq!(
        resolved.as_path(),
        worktree.as_path(),
        "the worktree root wins over the parent repository"
    );
    Ok(())
}
