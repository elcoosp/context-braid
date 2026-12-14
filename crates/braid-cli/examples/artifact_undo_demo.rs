//! M144 example — the undo seam end-to-end (`docs/milestones/M144.md`),
//! fully offline: apply an artifact into an isolated worktree, then
//! undo it — the safety checks run, the worktree and branch are
//! removed, and the provenance ledger records the revert. Nothing on
//! the host is touched.
//!
//! Run with `cargo run -p braid-cli --example artifact_undo_demo`.

use anyhow::{Result, ensure};
use braid_git::apply::{ApplyLimits, ApplyMode, ApplyOptions, PlannedFile, apply_artifact};
use braid_git::health::ScanOptions;
use braid_git::undo::{UndoOptions, undo_apply};
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    ensure!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn main() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("demo-repo");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "demo@contextbraid.dev"][..],
        &["config", "user.name", "Demo"][..],
        &["add", "."][..],
        &["commit", "-m", "feat: seed"][..],
    ] {
        git(&repo, args)?;
    }
    let outcome = apply_artifact(
        &repo,
        &[PlannedFile {
            path: std::path::PathBuf::from("src/app.rs"),
            bytes: Some(b"fn main() {}\n".to_vec()),
        }],
        &ApplyOptions {
            session_slug: "demo-session",
            short: "abc1234",
            mode: ApplyMode::Overlay,
            parent_dir: None,
            scan: ScanOptions::default(),
            confirm_sensitive: false,
            confirm_pipeline_critical: false,
            limits: ApplyLimits::default(),
        },
    )?;
    println!("applied {}", outcome.branch);

    // T1: the one-click revert — safety checks, then the inverse of the
    // apply's two writes.
    let undo = undo_apply(&repo, &outcome.branch, &UndoOptions::default())?;
    println!(
        "undone {} — base restored to {} (worktree removed: {})",
        undo.branch, undo.base_sha, undo.worktree_removed
    );
    let worktrees = git(&repo, &["worktree", "list", "--porcelain"])?;
    ensure!(
        !worktrees.contains("braid/"),
        "no braid worktree survives the undo"
    );
    println!("demo complete — the repository is byte-identical to the base");
    Ok(())
}
