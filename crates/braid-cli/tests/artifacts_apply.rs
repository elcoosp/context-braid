//! M140/M141 CLI acceptance (`docs/milestones/M140.md` T1/T3,
//! `docs/milestones/M141.md` T1-T3): the `braid artifacts apply` verb
//! drives the pipelines end-to-end against an injectable service.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! > **M140 A1.** "Applying to a repo with uncommitted changes leaves
//! > them untouched (test) and yields a reviewable branch."
//! > **M140 T3.** "…stores mapping artifact ↔ worktree ↔ branch."
//! > (the durable mapping the CLI records after the pipeline lands)
//!
//! The verb is the user-facing seam: ingest → apply → the state, the
//! location and the mapping all move together.

#![forbid(unsafe_code)]

use braid_cli::cli_artifacts::{ArtifactsArgs, run_artifacts};
use braid_model::artifact::{ArtifactKind, ArtifactOrigin};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{BraidStore, InMemoryStore};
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

/// Builds a small archive blob (the artifact the CLI applies).
fn archive_bytes() -> Result<Vec<u8>> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        writer
            .start_file("src/app.rs", zip::write::SimpleFileOptions::default())
            .map_err(|e| anyhow::anyhow!("zip: {e}"))?;
        std::io::Write::write_all(&mut writer, b"fn main() {}\n")
            .map_err(|e| anyhow::anyhow!("zip: {e}"))?;
        writer.finish().map_err(|e| anyhow::anyhow!("zip: {e}"))?;
    }
    Ok(buf.into_inner())
}

fn apply_args(id: &str, repo: &Path, dry_run: bool) -> ArtifactsArgs {
    let repo_arg = repo.display().to_string();
    if dry_run {
        ArtifactsArgs::parse_from(["artifacts", "apply", id, "--repo", &repo_arg, "--dry-run"])
    } else {
        ArtifactsArgs::parse_from(["artifacts", "apply", id, "--repo", &repo_arg])
    }
}

/// The user story: ingest an archive, apply it with uncommitted local
/// changes in the way, and find the reviewable branch plus the durable
/// mapping — the local checkout untouched.
#[test]
fn apply_verb_drives_the_m140_pipeline() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    // The user's uncommitted work (A1: it must survive).
    std::fs::write(repo.join("seed.txt"), "local edits\n")?;

    let cas_root = tmp.path().join("cas");
    let service = ArtifactService::new(&cas_root, store(), None, Arc::new(NoopOpener))?;
    let ingested = service.ingest(&IngestRequest {
        name: "feature.zip".to_string(),
        kind: ArtifactKind::Archive,
        bytes: archive_bytes()?,
        session: Some("sess-cli".to_string()),
        platform: "drop-inbox".to_string(),
        url: None,
        repo: Some(repo.display().to_string()),
        worktree: None,
        origin: ArtifactOrigin::DropInbox,
    })?;
    let id = ingested.id.clone();

    // The dry run previews and writes nothing.
    run_artifacts(&apply_args(&id, &repo, true), &service)?;
    ensure!(
        !repo.join("seed.txt").exists()
            || std::fs::read_to_string(repo.join("seed.txt"))? == "local edits\n",
        "the dry run leaves the checkout alone"
    );
    ensure!(
        service.apply_record(&id)?.is_none(),
        "the dry run records nothing"
    );

    // The real apply lands the reviewable branch.
    run_artifacts(&apply_args(&id, &repo, false), &service)?;
    let record = service
        .apply_record(&id)?
        .ok_or_else(|| anyhow::anyhow!("the CLI must record the mapping"))?;
    ensure!(
        record.branch.starts_with("braid/sess-cli/"),
        "the branch follows the plan's naming: {}",
        record.branch
    );
    ensure!(
        Path::new(&record.worktree).join("src/app.rs").exists(),
        "the artifact landed in the worktree"
    );
    let document = service
        .get(&id)?
        .ok_or_else(|| anyhow::anyhow!("document missing"))?;
    ensure!(
        document.state == braid_model::artifact::ArtifactState::Applied,
        "the state moved to applied"
    );
    // A1: the user's uncommitted edit is byte-identical.
    ensure!(
        std::fs::read_to_string(repo.join("seed.txt"))? == "local edits\n",
        "the local checkout is untouched"
    );
    ensure!(
        !repo.join("src/app.rs").exists(),
        "nothing leaked into the user's checkout"
    );
    Ok(())
}

/// The M141 flow: a patch artifact applies through the same verb.
#[test]
fn apply_verb_drives_the_m141_patch_flow() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;

    let cas_root = tmp.path().join("cas");
    let service = ArtifactService::new(&cas_root, store(), None, Arc::new(NoopOpener))?;
    let ingested = service.ingest(&IngestRequest {
        name: "fix.patch".to_string(),
        kind: ArtifactKind::Patch,
        bytes: b"diff --git a/seed.txt b/seed.txt\n--- a/seed.txt\n+++ b/seed.txt\n@@ -1 +1,2 @@\n seed\n+patched\n".to_vec(),
        session: Some("sess-patch".to_string()),
        platform: "cli".to_string(),
        url: None,
        repo: Some(repo.display().to_string()),
        worktree: None,
        origin: ArtifactOrigin::CliIngest,
    })?;
    let id = ingested.id.clone();
    run_artifacts(&apply_args(&id, &repo, false), &service)?;
    let record = service
        .apply_record(&id)?
        .ok_or_else(|| anyhow::anyhow!("mapping missing"))?;
    let applied = std::fs::read_to_string(Path::new(&record.worktree).join("seed.txt"))?;
    ensure!(
        applied == "seed\npatched\n",
        "the patch placed onto the base content: {applied:?}"
    );
    Ok(())
}

fn store() -> Arc<Mutex<Box<dyn BraidStore>>> {
    Arc::new(Mutex::new(
        Box::new(InMemoryStore::new()) as Box<dyn BraidStore>
    ))
}
