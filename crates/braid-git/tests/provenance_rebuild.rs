//! M195 T3 (`docs/milestones/M195.md`) — rebuild after history rewrites
//! via patch-id matching.
//!
//! Acceptance criterion pinned here (quote for plan-fidelity):
//! > **A1.** "After a rebase, ledger entries are re-linked for >= 95 % of
//! > commits in tests."
//!
//! The patch-id (`git patch-id --stable`) is content-identity: a rebase
//! or an amend rewrites the commit sha but keeps the diff, so the
//! patch-id survives and the ledger rows can follow their commits across
//! the rewrite.

#![forbid(unsafe_code)]

use braid_git::provenance::{commit_patch_id, relink_plan, scan_patch_ids};
use std::path::Path;
use std::process::Command;

use anyhow::{Result, ensure};

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    ensure!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn init_repo(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    git(dir, &["init", "-b", "main"])?;
    git(dir, &["config", "user.email", "ci@contextbraid.dev"])?;
    git(dir, &["config", "user.name", "CI"])?;
    git(dir, &["commit", "--allow-empty", "-m", "feat: seed"])?;
    Ok(())
}

fn commit_file(dir: &Path, name: &str, content: &str, message: &str) -> Result<String> {
    // The name may carry a directory (`src/file-0.rs`); create the
    // parent so the write cannot ENOENT (the pack-test `put` helper
    // convention).
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, content)?;
    git(dir, &["add", name])?;
    git(dir, &["commit", "-m", message])?;
    Ok(git(dir, &["rev-parse", "HEAD"])?.trim().to_string())
}

/// A1 — a five-commit branch rebased onto a new base keeps every
/// patch-id: the rebuild plan re-links 5/5 (>= 95 %).
#[test]
fn rebase_keeps_patch_ids_and_relinks_every_commit() -> Result<()> {
    let base = tempfile::tempdir()?;
    let repo = base.path().join("repo");
    init_repo(&repo)?;
    git(&repo, &["checkout", "-b", "work"])?;
    let mut shas = Vec::new();
    for index in 0..5 {
        let sha = commit_file(
            &repo,
            &format!("src/file-{index}.rs"),
            &format!("pub fn item{index}() {{}}\n"),
            &format!("feat: item {index}"),
        )?;
        shas.push(sha);
    }

    // The stored ledger rows: one per commit, keyed by patch-id.
    let stored: Vec<(String, String, String)> = shas
        .iter()
        .enumerate()
        .map(|(index, sha)| {
            Ok((
                format!("art-{index}"),
                commit_patch_id(&repo, sha)?,
                sha.clone(),
            ))
        })
        .collect::<Result<_>>()?;

    // The rebase: `main` advances and the branch replays onto it — every
    // sha is rewritten while the diffs (and patch-ids) stay identical.
    git(&repo, &["checkout", "main"])?;
    commit_file(&repo, "base.txt", "the new base\n", "feat: new base")?;
    git(&repo, &["checkout", "work"])?;
    git(&repo, &["rebase", "main"])?;
    let rewritten_head = git(&repo, &["rev-parse", "HEAD"])?.trim().to_string();
    let rewritten: Vec<String> = (0..5)
        .map(|index| {
            git(
                &repo,
                &["rev-parse", &format!("{rewritten_head}~{}", 4 - index)],
            )
        })
        .collect::<Result<Vec<String>, anyhow::Error>>()?
        .into_iter()
        .map(|sha| sha.trim().to_string())
        .collect();
    for (before, after) in shas.iter().zip(rewritten.iter()) {
        ensure!(before != after, "the rebase really rewrote the shas");
    }

    // The rebuild: scan the rewritten commits, match patch-ids, relink.
    let scan = scan_patch_ids(&repo, 100)?;
    let plan = relink_plan(&stored, &scan);
    let ratio = f64::from(u32::try_from(plan.len()).unwrap_or(0))
        / f64::from(u32::try_from(stored.len()).unwrap_or(1));
    ensure!(
        ratio >= 0.95,
        "A1: re-linked {} of {} commits (ratio {ratio:.2})",
        plan.len(),
        stored.len()
    );
    for candidate in &plan {
        let rewritten_sha = rewritten
            .iter()
            .find(|sha| commit_patch_id(&repo, sha).is_ok_and(|pid| pid == candidate.patch_id))
            .expect("the candidate's rewritten commit exists");
        ensure!(
            &candidate.new_commit_sha == rewritten_sha,
            "the plan points at the rewritten sha"
        );
    }
    Ok(())
}

/// The patch-id is stable under an amend (the smallest history rewrite)
/// and differs across different content.
#[test]
fn patch_ids_survive_amends_and_differ_across_content() -> Result<()> {
    let base = tempfile::tempdir()?;
    let repo = base.path().join("repo");
    init_repo(&repo)?;
    let sha_a = commit_file(&repo, "a.txt", "alpha\n", "feat: alpha")?;
    let id_a = commit_patch_id(&repo, &sha_a)?;
    ensure!(!id_a.is_empty(), "the patch-id is a hash, not empty");

    std::fs::write(repo.join("a.txt"), "alpha\n")?;
    git(
        &repo,
        &[
            "commit",
            "--amend",
            "--no-edit",
            "--date",
            "2020-01-01T00:00:00Z",
        ],
    )?;
    let amended = git(&repo, &["rev-parse", "HEAD"])?.trim().to_string();
    ensure!(amended != sha_a, "the amend rewrote the sha");
    let id_amended = commit_patch_id(&repo, &amended)?;
    ensure!(
        id_a == id_amended,
        "the patch-id survives the amend ({id_a} vs {id_amended})"
    );

    let sha_b = commit_file(&repo, "b.txt", "beta\n", "feat: beta")?;
    let id_b = commit_patch_id(&repo, &sha_b)?;
    ensure!(
        id_a != id_b,
        "different content carries different patch-ids"
    );
    Ok(())
}
