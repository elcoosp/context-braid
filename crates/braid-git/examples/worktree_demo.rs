//! M68 demo (`docs/milestones/M68.md`): create a repository, add two
//! worktrees under the predictable `<repo>-<branch>` names, list them with
//! the native metadata reader, classify the parent relation, prune stale
//! metadata and remove a dirty worktree with the T4 confirmation flag.
//!
//! Run: `cargo run -p braid-git --example worktree_demo`

use braid_git::worktrees::{
    classify_worktree, create_worktree, list_worktrees, prune_stale, remove_worktree,
};
use std::process::Command;

fn main() -> anyhow::Result<()> {
    let root = tempfile::TempDir::new()?;
    let repo = root.path().join("oxide-core");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("README.md"), "# demo\n")?;
    let steps: [&[&str]; 5] = [
        &["init", "-b", "main"],
        &["config", "user.email", "demo@contextbraid.dev"],
        &["config", "user.name", "Demo"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
    ];
    for args in steps {
        let out = Command::new("git").args(args).current_dir(&repo).output()?;
        anyhow::ensure!(out.status.success(), "git {args:?} failed");
    }

    // T1: create — the predictable `<repo>-<branch>` names, one per agent.
    let one = create_worktree(&repo, "feat/one", None)?;
    let two = create_worktree(&repo, "feat/two", None)?;
    println!("created {}", one.path.display());
    println!("created {}", two.path.display());

    // T1: list — the native metadata reader (no subprocess).
    for worktree in list_worktrees(&repo)? {
        println!(
            "listed {} branch={} main={}",
            worktree.path.display(),
            if worktree.branch.is_empty() {
                "(detached)"
            } else {
                &worktree.branch
            },
            worktree.is_main
        );
    }

    // T1: relate — the parent relation the dashboard groups on (A1).
    if let Some(parent) = classify_worktree(&one.path) {
        println!(
            "relation: {} → {} on {}",
            one.path.display(),
            parent.repo_path.display(),
            parent.branch
        );
    }

    // T4: refuse deleting a dirty worktree, then remove it with the
    // explicit confirmation (the UI's confirmation dialog).
    std::fs::write(one.path.join("agent.patch"), "uncommitted work")?;
    let refused = remove_worktree(&repo, &one.path, false);
    println!(
        "unconfirmed removal of a dirty worktree: {refused_err}",
        refused_err = match &refused {
            Err(err) => format!("refused ({err:#})"),
            Ok(_) => "unexpectedly allowed".to_string(),
        }
    );
    let removed = remove_worktree(&repo, &one.path, true)?;
    println!("confirmed removal: removed={}", removed.removed);

    // T1: prune — a vanished working tree leaves stale metadata behind.
    std::fs::remove_dir_all(&two.path)?;
    let pruned = prune_stale(&repo)?;
    println!("pruned stale entries: {pruned}");

    Ok(())
}
