//! M143 example — the publish pipeline end-to-end
//! (`docs/milestones/M143.md`), fully offline: the "forge" is skipped
//! via the dry run (T2), so the demo shows the plan the pipeline would
//! push: the amend message, the signing state and the provenance
//! footer. Nothing on the host is touched.
//!
//! Run with `cargo run -p braid-cli --example artifact_publish_demo`.

use braid_git::apply::{ApplyLimits, ApplyMode, ApplyOptions, PlannedFile, apply_artifact};
use braid_git::forge::ForgeRepoRef;
use braid_git::health::ScanOptions;
use braid_git::publish::{PublishOptions, provenance_footer, publish_artifact};
use std::path::Path;
use std::process::Command;

use anyhow::{Result, ensure};

/// A dry run never reaches the forge — the client is never called, so
/// the forge handle is a typed placeholder (M79 T3 capability honesty).
struct NoForge;

#[async_trait::async_trait]
impl braid_git::ForgePrCreate for NoForge {
    async fn create_pull_request(
        &self,
        _repo: &ForgeRepoRef,
        _draft: &braid_git::ForgePrDraft,
    ) -> Result<braid_git::ForgePullRequest, braid_git::ForgeError> {
        Err(braid_git::ForgeError::Unsupported("dry run".into()))
    }
}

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
    // The M140 apply pipeline produces the reviewed branch/worktree.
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
    println!("applied onto {}", outcome.branch);

    // T2: the dry run computes the plan and touches nothing.
    let options = PublishOptions {
        repo: &repo,
        worktree: &outcome.worktree_path,
        branch: &outcome.branch,
        base_branch: "main",
        title: "feat: the demo artifact",
        body: "Automated demo publish",
        pr_labels: Vec::new(),
        pr_assignees: Vec::new(),
        trailer: Some("Co-authored-by: Braid Agent <agent@contextbraid.local>".to_string()),
        amend_message: None,
        dry_run: true,
        confirm_protected: false,
        protected_branches: vec!["main".to_string()],
        forge_ref: Some(ForgeRepoRef {
            host: "github.com".to_string(),
            owner: "demo".to_string(),
            repo: "repo".to_string(),
        }),
    };
    let plan = tokio::runtime::Runtime::new()?
        .block_on(async { publish_artifact(&options, &NoForge).await })?;
    println!(
        "dry run: tip {} (signing {})",
        plan.commit_sha, plan.signing
    );
    println!(
        "{}",
        provenance_footer(&plan.commit_sha, "demo-session", "cli", "n/a")
    );
    println!("demo complete — the plan is ready for the real publish");
    Ok(())
}
