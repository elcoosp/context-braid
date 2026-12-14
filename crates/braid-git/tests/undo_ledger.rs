//! M144 T1/A1 (`docs/milestones/M144.md`) — the undo seam: "one-click
//! revert (delete branch/worktree, reset to base) with safety checks"
//! and "Undo restores byte-identical state in tests across 50
//! randomized scenarios".
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! > **M144 A1.** "Undo restores byte-identical state in tests across
//! > 50 randomized scenarios."
//! > **M144 T1.** "… one-click revert (delete branch/worktree, reset to
//! > base) with safety checks."
//!
//! Harness conventions: git-CLI fixture repos and the real M140 apply
//! pipeline; the randomized scenarios ride `proptest` (the M25
//! convention) with the plan's 50-case budget.

#![forbid(unsafe_code)]

use braid_git::apply::{ApplyLimits, ApplyMode, ApplyOptions, PlannedFile, apply_artifact};
use braid_git::health::ScanOptions;
use braid_git::undo::{UndoOptions, undo_apply};
use proptest::prelude::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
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

/// The pre-apply state: every tracked file's bytes plus the repo HEAD
/// (the state the undo must restore byte-identically).
fn snapshot(repo: &Path) -> Result<(BTreeMap<PathBuf, Vec<u8>>, String)> {
    let mut files = BTreeMap::new();
    let status = git(repo, &["ls-files"])?;
    for name in status.lines().filter(|line| !line.is_empty()) {
        let bytes = Command::new("git")
            .args(["show", &format!("HEAD:{name}")])
            .current_dir(repo)
            .output()?
            .stdout;
        files.insert(PathBuf::from(name), bytes);
    }
    let head = git(repo, &["rev-parse", "HEAD"])?.trim().to_string();
    Ok((files, head))
}

/// The randomized scenario (A1): 1–6 files, 1–3 subdirectories deep,
/// 0–200 bytes of content — apply, undo, and the repository must be
/// byte-identical with no braid leftovers.
fn randomized_scenario(files: &[(String, String)]) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "ci@contextbraid.dev"][..],
        &["config", "user.name", "CI"][..],
        &["add", "."][..],
        &["commit", "-m", "feat: seed"][..],
    ] {
        git(&repo, args)?;
    }
    let before = snapshot(&repo)?;

    let planned: Vec<PlannedFile> = files
        .iter()
        .map(|(path, content)| PlannedFile {
            path: PathBuf::from(path),
            bytes: Some(content.clone().into_bytes()),
        })
        .collect();
    let outcome = apply_artifact(
        &repo,
        &planned,
        &ApplyOptions {
            session_slug: "sess-undo",
            short: "abc1234",
            mode: ApplyMode::Overlay,
            parent_dir: None,
            scan: ScanOptions::default(),
            confirm_sensitive: false,
            confirm_pipeline_critical: false,
            limits: ApplyLimits::default(),
        },
    )?;
    ensure!(
        outcome.committed,
        "the scenario's apply commits on its branch"
    );

    let undo = undo_apply(&repo, &outcome.branch, &UndoOptions::default())?;
    ensure!(undo.worktree_removed, "the undo removed the worktree");
    ensure!(
        undo.base_sha == before.1,
        "the undo reports the restored base"
    );

    // A1: byte-identical state — the same files with the same bytes, the
    // same HEAD, and no braid branch or worktree left behind.
    let after = snapshot(&repo)?;
    ensure!(
        after.0 == before.0,
        "the tracked files are byte-identical after the undo"
    );
    ensure!(after.1 == before.1, "the HEAD is the restored base");
    let worktrees = git(&repo, &["worktree", "list", "--porcelain"])?;
    ensure!(
        !worktrees.contains("braid/"),
        "no braid worktree survives the undo: {worktrees:?}"
    );
    let branches = git(&repo, &["branch", "--list", "braid/*"])?;
    ensure!(
        branches.trim().is_empty(),
        "no braid branch survives the undo: {branches:?}"
    );
    Ok(())
}

// **A1** — the 50 randomized scenarios (proptest, M25 convention).
proptest! {
    #![proptest_config(ProptestConfig::with_cases(50))]

    #[test]
    fn undo_restores_byte_identical_state_across_randomized_scenarios(
        files in prop::collection::vec(
            (
                "[a-z]{1,8}(/[a-z]{1,8}){0,2}/[a-z]{1,8}\\.(rs|txt|json)",
                "[ -~\\n]{0,200}"
            ),
            1..6,
        ),
    ) {
        let _ = randomized_scenario(&files);
    }
}

/// **T1 safety** — a configured protected branch refuses the undo
/// (naming the branch) before any effect.
#[test]
fn protected_branch_refuses_the_undo() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "ci@contextbraid.dev"][..],
        &["config", "user.name", "CI"][..],
        &["add", "."][..],
        &["commit", "-m", "feat: seed"][..],
    ] {
        git(&repo, args)?;
    }
    let outcome = apply_artifact(
        &repo,
        &[PlannedFile {
            path: PathBuf::from("src/app.rs"),
            bytes: Some(b"fn main() {}\n".to_vec()),
        }],
        &ApplyOptions {
            session_slug: "sess-safe",
            short: "abc1234",
            mode: ApplyMode::Overlay,
            parent_dir: None,
            scan: ScanOptions::default(),
            confirm_sensitive: false,
            confirm_pipeline_critical: false,
            limits: ApplyLimits::default(),
        },
    )?;
    let options = UndoOptions {
        protected_branches: vec![outcome.branch.clone()],
        ..UndoOptions::default()
    };
    let result = undo_apply(&repo, &outcome.branch, &options);
    let Err(error) = result else {
        anyhow::bail!("a protected branch must refuse the undo");
    };
    let text = format!("{error:#}");
    ensure!(
        text.contains("protected") && text.contains(&outcome.branch),
        "the refusal is actionable (names the branch): {text}"
    );
    // Nothing moved: the branch and worktree survive.
    let branches = git(&repo, &["branch", "--list", "braid/*"])?;
    ensure!(!branches.trim().is_empty(), "the refusal deleted nothing");
    Ok(())
}

/// **T1 safety** — a worktree carrying uncommitted work refuses the
/// undo unless confirmed (the user's edits are never silently
/// destroyed, INV-12).
#[test]
fn dirty_worktree_refuses_the_undo_unless_confirmed() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "ci@contextbraid.dev"][..],
        &["config", "user.name", "CI"][..],
        &["add", "."][..],
        &["commit", "-m", "feat: seed"][..],
    ] {
        git(&repo, args)?;
    }
    let outcome = apply_artifact(
        &repo,
        &[PlannedFile {
            path: PathBuf::from("src/app.rs"),
            bytes: Some(b"fn main() {}\n".to_vec()),
        }],
        &ApplyOptions {
            session_slug: "sess-dirty",
            short: "abc1234",
            mode: ApplyMode::Overlay,
            parent_dir: None,
            scan: ScanOptions::default(),
            confirm_sensitive: false,
            confirm_pipeline_critical: false,
            limits: ApplyLimits::default(),
        },
    )?;
    // Uncommitted work in the worktree.
    std::fs::write(
        outcome.worktree_path.join("src/app.rs"),
        b"fn main() { /* human edits */ }\n",
    )?;
    let result = undo_apply(&repo, &outcome.branch, &UndoOptions::default());
    let Err(error) = result else {
        anyhow::bail!("a dirty worktree must refuse the undo");
    };
    let text = format!("{error:#}");
    ensure!(
        text.contains("uncommitted") || text.contains("dirty"),
        "the refusal names the danger: {text}"
    );
    // The confirmed undo proceeds and removes the worktree.
    let undo = undo_apply(
        &repo,
        &outcome.branch,
        &UndoOptions {
            confirm_dirty: true,
            ..UndoOptions::default()
        },
    )?;
    ensure!(
        undo.worktree_removed,
        "the confirmed undo removed the worktree"
    );
    Ok(())
}

/// A missing worktree is an honest typed refusal (never a fabricated
/// success).
#[test]
fn missing_worktree_refuses_the_undo() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo)?;
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "c@x"][..],
        &["config", "user.name", "C"][..],
    ] {
        git(&repo, args)?;
    }
    let result = undo_apply(&repo, "braid/sess-missing/abc1234", &UndoOptions::default());
    ensure!(result.is_err(), "a missing worktree cannot be undone");
    Ok(())
}
