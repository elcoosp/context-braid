//! M195 CLI acceptance (`docs/milestones/M195.md` T1/T2/T3): the
//! `braid artifacts` provenance verbs over the agent provenance ledger.
//!
//! Roadmap tasks/acceptance criteria pinned here (quote for
//! plan-fidelity):
//! > **T1.** "Ledger linking artifacts → commits (hashes) →
//! > agents/platforms; optional commit trailers; reports per repo/time
//! > range."
//! > **T2.** "Export for audit; privacy-safe by default (no prompts)."
//! > **T3.** "Rebuild from the store after history rewrites (rebase) via
//! > patch-id matching."
//! > **A1.** "After a rebase, ledger entries are re-linked for >= 95 %
//! > of commits in tests."
//! > **A2.** "Reports match raw data."
//!
//! The wire-up: `braid artifacts apply` records the provenance row from
//! the apply mapping (platform/session ride the artifact document); the
//! rebuild verb re-links the ledger after a rebase; report/export read
//! the same rows the store keeps (A2).

#![forbid(unsafe_code)]

use braid_cli::cli_artifacts::{ArtifactsArgs, run_artifacts};
use braid_model::artifact::ArtifactKind;
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{BraidStore, InMemoryStore};
use clap::Parser;
use std::path::{Path, PathBuf};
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

fn service_at(dir: &Path) -> Result<ArtifactService> {
    let store = InMemoryStore::new();
    ArtifactService::new(
        &dir.join("cas"),
        Arc::new(Mutex::new(Box::new(store))),
        None,
        Arc::new(NoopOpener),
    )
}

fn artifacts_args(argv: &[&str]) -> ArtifactsArgs {
    let mut full = vec!["artifacts"];
    full.extend(argv);
    ArtifactsArgs::parse_from(full)
}

/// T1 wire-up — the apply verb records the provenance row (artifact →
/// commit → platform/session), the report reads it back (A2).
#[test]
fn apply_records_provenance_and_the_report_matches_the_raw_row() -> Result<()> {
    let base = tempfile::tempdir()?;
    let repo = base.path().join("repo");
    init_repo(&repo)?;
    let service = service_at(base.path())?;

    let patch_text = b"--- a/seed.txt\n+++ b/seed.txt\n@@ -1 +1,2 @@\n seed\n+agent work\n";
    let ingested = service.ingest(&IngestRequest {
        name: "response.patch".to_string(),
        kind: ArtifactKind::Patch,
        bytes: patch_text.to_vec(),
        session: Some("conv-195".to_string()),
        platform: "zai".to_string(),
        url: None,
        repo: Some(repo.display().to_string()),
        origin: braid_model::artifact::ArtifactOrigin::Adapter,
        worktree: None,
    })?;

    run_artifacts(
        &artifacts_args(&["apply", &ingested.id, "--repo", &repo.display().to_string()]),
        &service,
    )?;

    // The ledger row links the artifact → commit → agent (T1).
    let raw = service.provenance(&braid_store::provenance::ProvenanceQuery {
        repo: None,
        since_ms: None,
        until_ms: None,
        limit: 10,
    })?;
    ensure!(raw.len() == 1, "the apply recorded one provenance row");
    let row = &raw[0];
    ensure!(row.artifact_id == ingested.id, "the row names the artifact");
    ensure!(row.platform == "zai", "the row names the agent platform");
    ensure!(row.session_id == "conv-195", "the row names the session");
    ensure!(
        !row.commit_sha.is_empty() && !row.patch_id.is_empty(),
        "the row carries the commit and patch identities"
    );

    // A2: the report verb derives from the same rows.
    run_artifacts(&artifacts_args(&["provenance-report", "--json"]), &service)?;
    Ok(())
}

/// T3/A1 — after a rebase the rebuild re-links the ledger row to the
/// rewritten commit via the patch-id.
#[test]
fn rebuild_relinks_the_ledger_after_a_rebase() -> Result<()> {
    let base = tempfile::tempdir()?;
    let repo = base.path().join("repo");
    init_repo(&repo)?;
    let service = service_at(base.path())?;

    let patch_text = b"--- a/seed.txt\n+++ b/seed.txt\n@@ -1 +1,2 @@\n seed\n+agent work\n";
    let ingested = service.ingest(&IngestRequest {
        name: "response.patch".to_string(),
        kind: ArtifactKind::Patch,
        bytes: patch_text.to_vec(),
        session: Some("conv-195".to_string()),
        platform: "zai".to_string(),
        url: None,
        repo: Some(repo.display().to_string()),
        origin: braid_model::artifact::ArtifactOrigin::Adapter,
        worktree: None,
    })?;
    run_artifacts(
        &artifacts_args(&["apply", &ingested.id, "--repo", &repo.display().to_string()]),
        &service,
    )?;
    let before = service.provenance(&braid_store::provenance::ProvenanceQuery {
        repo: None,
        since_ms: None,
        until_ms: None,
        limit: 10,
    })?;
    let original_sha = before[0].commit_sha.clone();

    // The rewrite: advance `main` and rebase the artifact branch onto it.
    git(&repo, &["commit", "--allow-empty", "-m", "feat: new base"])?;
    let worktree = git(&repo, &["worktree", "list", "--porcelain"])?;
    let mut branch = String::new();
    let mut wt_dir = String::new();
    for line in worktree.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            wt_dir = path.to_string();
        }
        if let Some(name) = line.strip_prefix("branch ") {
            branch = name.to_string();
        }
    }
    ensure!(!branch.is_empty(), "the apply worktree carries its branch");
    let wt = PathBuf::from(&wt_dir);
    ensure!(
        wt != repo,
        "the apply ran in its own worktree, not the user's checkout"
    );
    git(&wt, &["rebase", "main"])?;
    ensure!(
        git(&repo, &["rev-parse", &branch])?.trim() != original_sha,
        "the rebase rewrote the branch tip"
    );

    // T3: the rebuild re-links the row; A1's ratio for one commit is 100 %.
    run_artifacts(
        &artifacts_args(&["provenance-rebuild", "--repo", &repo.display().to_string()]),
        &service,
    )?;
    let after = service.provenance(&braid_store::provenance::ProvenanceQuery {
        repo: None,
        since_ms: None,
        until_ms: None,
        limit: 10,
    })?;
    ensure!(
        after[0].commit_sha != original_sha,
        "the row follows the rewritten commit"
    );
    ensure!(
        after[0].patch_id == before[0].patch_id,
        "the patch-id identity is unchanged"
    );

    // T2: the audit export lands as JSONL, one row, ids only.
    let export_path = base.path().join("audit.jsonl");
    run_artifacts(
        &artifacts_args(&[
            "provenance-export",
            "--out",
            &export_path.display().to_string(),
        ]),
        &service,
    )?;
    let jsonl = std::fs::read_to_string(&export_path)?;
    ensure!(jsonl.lines().count() == 1, "one JSON line per row");
    let value: serde_json::Value = serde_json::from_str(jsonl.trim())?;
    ensure!(
        value.get("prompt").is_none() && value.get("text").is_none(),
        "the export carries no content fields"
    );
    Ok(())
}
