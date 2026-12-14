//! M142 example — the review-and-test loop end-to-end
//! (`docs/milestones/M142.md`).
//!
//! Builds a synthetic repository whose per-repo review config
//! (`.braid-review.toml`) runs `sh` steps — one passing, one failing —
//! ingests a trivial artifact through the real M131 service, applies it
//! into an isolated worktree with `--review` semantics (the M140
//! pipeline), and prints the recorded review status with the first
//! failure excerpt. Nothing on the host is touched: everything lives in
//! a temp directory, and every step runs under the scrubbed-env tier.
//!
//! Run with `cargo run -p braid-cli --example artifact_review_demo`.

use anyhow::{Context, Result, ensure};
use braid_cli::cli_artifacts::{ArtifactsArgs, run_artifacts};
use braid_model::artifact::{ArtifactKind, ArtifactOrigin};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{BraidStore, InMemoryStore};
use clap::Parser;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    ensure!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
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

fn main() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("demo-repo");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    // The per-repo review config rides the repository itself, so every
    // worktree the apply creates inherits it (M142 T1: "allow per-repo
    // configuration"). Values are argv — run directly, never a shell.
    std::fs::write(
        repo.join(".braid-review.toml"),
        "[commands]\ntest = [\"sh\", \"-c\", \"echo 'error: the demo failure'; exit 1\"]\n",
    )?;
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "demo@contextbraid.dev"][..],
        &["config", "user.name", "Demo"][..],
        &["add", "."][..],
        &["commit", "-m", "feat: seed the demo repo"][..],
    ] {
        git(&repo, args)?;
    }

    // The M131 service over the in-memory store (the demo owns its CAS
    // root in the same temp dir).
    let store: Arc<Mutex<Box<dyn BraidStore>>> = Arc::new(Mutex::new(
        Box::new(InMemoryStore::new()) as Box<dyn BraidStore>,
    ));
    let service = ArtifactService::new(
        &tmp.path().join("cas"),
        Arc::clone(&store),
        None,
        Arc::new(NoopOpener),
    )?;
    let ingested = service.ingest(&IngestRequest {
        name: "demo-fix.zip".to_string(),
        kind: ArtifactKind::Archive,
        bytes: archive_bytes()?,
        session: Some("demo-session".to_string()),
        platform: "cli".to_string(),
        url: None,
        repo: Some(repo.display().to_string()),
        worktree: None,
        origin: ArtifactOrigin::CliIngest,
    })?;
    println!("ingested {} (sha {}…)", ingested.id, ingested.sha256);

    // The on-apply trigger (T3): `apply --review` runs the loop right
    // after the M140 mapping lands.
    let args = ArtifactsArgs::parse_from([
        "artifacts",
        "apply",
        &ingested.id,
        "--repo",
        &repo.display().to_string(),
        "--review",
    ]);
    run_artifacts(&args, &service)?;

    // The recorded status (T2): the verdict, the bounded log and the
    // first failure excerpt, joined onto the artifact's record.
    let record = service
        .review_record(&ingested.id)?
        .ok_or_else(|| anyhow::anyhow!("the demo recorded no review"))?;
    println!("review status: {}", record.status);
    println!("summary: {}", record.summary);
    println!("duration: {} ms", record.duration_ms);
    if let Some(excerpt) = &record.first_failure {
        println!("first failure:");
        for line in excerpt.lines() {
            println!("  {line}");
        }
    }
    ensure!(
        record.status == "failed",
        "the demo's failing step records a failed status"
    );
    let mapping = service
        .apply_record(&ingested.id)?
        .context("the apply mapping lands before the review")?;
    println!("reviewed worktree: {}", mapping.worktree);
    println!("demo complete — the artifact carries its review status");
    Ok(())
}
