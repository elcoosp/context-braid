//! M142 T3 (`docs/milestones/M142.md`) — the manual trigger: the
//! `braid artifacts review` verb and the `apply --review` on-apply
//! trigger, plus the T2 render ("show results as a status on the
//! artifact").
//!
//! Roadmap task pinned here (quoted for plan-fidelity):
//! > **T3.** Trigger options: manual, on apply, on artifact received
//! > (if opted in).
//!
//! The harness mirrors `artifacts_apply.rs` (M140): a git-CLI fixture
//! repo, an injectable service over the in-memory store, and a
//! `.braid-review.toml` override so the steps run `sh -c` (no network,
//! no toolchain needed).

#![forbid(unsafe_code)]

use braid_cli::cli_artifacts::{ArtifactsArgs, artifact_status_json, run_artifacts};
use braid_model::artifact::{ArtifactKind, ArtifactOrigin, ArtifactState};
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

fn init_repo(dir: &Path, review_toml: &str) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("seed.txt"), "seed\n")?;
    // The per-repo review config rides the repo itself, so every worktree
    // the apply creates inherits it (T1: "allow per-repo configuration").
    std::fs::write(dir.join(".braid-review.toml"), review_toml)?;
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

fn store() -> Arc<Mutex<Box<dyn BraidStore>>> {
    Arc::new(Mutex::new(
        Box::new(InMemoryStore::new()) as Box<dyn BraidStore>
    ))
}

fn ingest(service: &ArtifactService, repo: &Path) -> Result<String> {
    let ingested = service.ingest(&IngestRequest {
        name: "feature.zip".to_string(),
        kind: ArtifactKind::Archive,
        bytes: archive_bytes()?,
        session: Some("sess-review".to_string()),
        platform: "cli".to_string(),
        url: None,
        repo: Some(repo.display().to_string()),
        worktree: None,
        origin: ArtifactOrigin::CliIngest,
    })?;
    Ok(ingested.id.clone())
}

/// **T3 "on apply"** — `apply --review` runs the loop right after the
/// mapping lands and records the status on the artifact.
#[test]
fn apply_with_review_runs_the_loop_and_records_the_result() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(
        &repo,
        "[commands]\ntest = [\"sh\", \"-c\", \"echo 'error: boom'; exit 1\"]\n",
    )?;
    let service =
        ArtifactService::new(&tmp.path().join("cas"), store(), None, Arc::new(NoopOpener))?;
    let id = ingest(&service, &repo)?;

    let repo_arg = repo.display().to_string();
    let args =
        ArtifactsArgs::parse_from(["artifacts", "apply", &id, "--repo", &repo_arg, "--review"]);
    run_artifacts(&args, &service)?;

    let record = service
        .review_record(&id)?
        .ok_or_else(|| anyhow::anyhow!("--review records the result"))?;
    ensure!(
        record.status == "failed",
        "the failing override fails the review: {}",
        record.status
    );
    let excerpt = record
        .first_failure
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("the record carries the excerpt"))?;
    ensure!(
        excerpt.contains("error: boom"),
        "the excerpt names it: {excerpt:?}"
    );
    ensure!(
        service.apply_record(&id)?.is_some(),
        "the apply mapping still lands first"
    );
    Ok(())
}

/// **T3 "manual"** — the `review` verb re-reviews an applied artifact
/// from its durable mapping; a passing override records a pass, and the
/// T2 render surfaces the status on the artifact document.
#[test]
fn review_verb_reviews_the_applied_artifact() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(
        &repo,
        "[commands]\ntest = [\"sh\", \"-c\", \"echo suite-ok\"]\n",
    )?;
    let service =
        ArtifactService::new(&tmp.path().join("cas"), store(), None, Arc::new(NoopOpener))?;
    let id = ingest(&service, &repo)?;

    // Before an apply: the manual trigger refuses honestly (INV-15 —
    // there is no worktree to run the checks in).
    let before = ArtifactsArgs::parse_from(["artifacts", "review", &id]);
    ensure!(
        run_artifacts(&before, &service).is_err(),
        "review without an apply mapping is a refusal, not a silent pass"
    );

    let repo_arg = repo.display().to_string();
    let apply_args = ArtifactsArgs::parse_from(["artifacts", "apply", &id, "--repo", &repo_arg]);
    run_artifacts(&apply_args, &service)?;

    let review_args = ArtifactsArgs::parse_from(["artifacts", "review", &id]);
    run_artifacts(&review_args, &service)?;
    let record = service
        .review_record(&id)?
        .ok_or_else(|| anyhow::anyhow!("the manual review records"))?;
    ensure!(
        record.status == "passed" && record.log.contains("suite-ok"),
        "the passing override records the pass: {} / {:?}",
        record.status,
        record.log
    );

    // T2: the status rides the artifact render (its own record — the M6
    // wire schema stays untouched).
    let document = service
        .get(&id)?
        .ok_or_else(|| anyhow::anyhow!("document missing"))?;
    ensure!(
        document.state == ArtifactState::Applied,
        "the document state is unchanged by the review"
    );
    let json = artifact_status_json(&document, Some(&record))?;
    ensure!(
        json.contains("\"review\"") && json.contains("\"passed\""),
        "the render joins the review status: {json}"
    );
    Ok(())
}
