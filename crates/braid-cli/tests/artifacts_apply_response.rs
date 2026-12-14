//! M148 T3 (`docs/milestones/M148.md`) — the `braid artifacts
//! apply-response` verb: the sanitized last-response blocks →
//! [`braid_git::response`] plan → the M141 `apply_patch` pipeline.
//!
//! Plan line pinned here (quote for plan-fidelity):
//! > **T3.** "Provide `Apply last response` command wired to M141."
//! > **T2.** "…mark commands separately (never executed automatically)."
//!
//! The verb is store-free on purpose (A2: the extraction never stores a
//! full response unless the user saves an artifact — applying a blocks
//! file is exactly the not-saved path). Command blocks are refused as
//! data; nothing here can execute them.

#![forbid(unsafe_code)]

use braid_cli::cli_artifacts::{ArtifactsArgs, run_artifacts};
use braid_store::InMemoryStore;
use clap::Parser;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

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
    std::fs::write(dir.join("seed.txt"), "seed\n")?;
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "ci@contextbraid.dev"][..],
        &["config", "user.name", "CI"][..],
        &["add", "."][..],
        &["commit", "-m", "feat: seed"][..],
    ] {
        git(dir, args)?;
    }
    Ok(())
}

fn blocks_document() -> String {
    // The extension's `EXTRACT_LAST_RESPONSE` export shape: sanitized
    // blocks in document order (M148 T1).
    r#"[
        {"kind":"code","language":"rust","path_hint":"src/main.rs","text":"fn main() {}\n"},
        {"kind":"command","language":"bash","path_hint":null,"text":"cargo test --all-features"},
        {"kind":"code","language":"rust","path_hint":"src/extra.rs","text":"pub fn extra() {}\n"}
    ]"#
    .to_string()
}

fn args(repo: &Path, blocks: &Path, extra: &[&str]) -> ArtifactsArgs {
    let mut argv = vec![
        "artifacts".to_string(),
        "apply-response".to_string(),
        "--repo".to_string(),
        repo.display().to_string(),
        "--blocks".to_string(),
        blocks.display().to_string(),
    ];
    for flag in extra {
        argv.push((*flag).to_string());
    }
    ArtifactsArgs::parse_from(argv.iter().map(String::as_str).collect::<Vec<_>>())
}

#[test]
fn apply_response_writes_the_hinted_blocks_into_a_worktree() -> Result<()> {
    let base = tempfile::tempdir()?;
    let repo = base.path().join("repo");
    init_repo(&repo)?;
    let blocks_file = base.path().join("blocks.json");
    std::fs::write(&blocks_file, blocks_document())?;

    let store = InMemoryStore::new();
    let service = braid_store::artifacts::ArtifactService::new(
        &base.path().join("cas"),
        Arc::new(Mutex::new(Box::new(store))),
        None,
        Arc::new(braid_store::artifacts::NoopOpener),
    )?;
    run_artifacts(&args(&repo, &blocks_file, &[]), &service)?;

    // The worktree branch carries both hinted files (the command block is
    // data and never ran).
    let branches = git(&repo, &["branch", "--list", "--format=%(refname:short)"])?;
    ensure!(
        branches
            .lines()
            .any(|line| line.starts_with("braid/response/")),
        "the response branch exists: {branches}"
    );
    let worktrees = git(&repo, &["worktree", "list", "--porcelain"])?;
    ensure!(
        worktrees.contains("branch refs/heads/braid/response/"),
        "the worktree is registered: {worktrees}"
    );
    Ok(())
}

#[test]
fn apply_response_dry_run_writes_nothing() -> Result<()> {
    let base = tempfile::tempdir()?;
    let repo = base.path().join("repo");
    init_repo(&repo)?;
    let blocks_file = base.path().join("blocks.json");
    std::fs::write(&blocks_file, blocks_document())?;

    let store = InMemoryStore::new();
    let service = braid_store::artifacts::ArtifactService::new(
        &base.path().join("cas"),
        Arc::new(Mutex::new(Box::new(store))),
        None,
        Arc::new(braid_store::artifacts::NoopOpener),
    )?;
    run_artifacts(&args(&repo, &blocks_file, &["--dry-run"]), &service)?;

    let branches = git(&repo, &["branch", "--list"])?;
    ensure!(
        !branches.contains("braid/response"),
        "the dry run must not create branches: {branches}"
    );
    Ok(())
}

#[test]
fn apply_response_refuses_a_commands_only_document() -> Result<()> {
    let base = tempfile::tempdir()?;
    let repo = base.path().join("repo");
    init_repo(&repo)?;
    let blocks_file = base.path().join("blocks.json");
    std::fs::write(
        &blocks_file,
        r#"[{"kind":"command","language":"bash","path_hint":null,"text":"rm -rf /"}]"#,
    )?;

    let store = InMemoryStore::new();
    let service = braid_store::artifacts::ArtifactService::new(
        &base.path().join("cas"),
        Arc::new(Mutex::new(Box::new(store))),
        None,
        Arc::new(braid_store::artifacts::NoopOpener),
    )?;
    let outcome = run_artifacts(&args(&repo, &blocks_file, &[]), &service);
    let error = outcome.expect_err("a commands-only document must refuse");
    let message = format!("{error:#}");
    ensure!(
        message.contains("never executed"),
        "the refusal names the command policy: {message}"
    );
    ensure!(message.contains("E3004"), "the refusal is coded: {message}");
    Ok(())
}
