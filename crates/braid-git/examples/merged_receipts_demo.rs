//! The M77 merged-receipts demo (`docs/milestones/M77.md`): a synthetic
//! forge answers merged receipts; the refresher primes the last-good cache
//! and the reads show the TTL-driven freshness/staleness the cockpit
//! displays (A1: merges appear without local activity; A2: last-good with
//! a stale indicator).
//!
//! Run it: `cargo run -p braid-git --example merged_receipts_demo`

use braid_git::ForgePrCreate;
use braid_git::forge::{Forge, ForgeError, ForgeRepoInfo, ForgeRepoRef};
use braid_git::forge_worker::{cached_pr_receipts, receipts_fresh, receipts_stale};
use braid_model::MergedPr;
use std::path::PathBuf;
use std::sync::Arc;

struct SyntheticForge;

fn receipt(number: u64) -> MergedPr {
    MergedPr {
        number,
        title: format!("feat: merged #{number}"),
        url: format!("https://github.com/o/r/{number}"),
        merged_at_ms: 1_796_635_800_000,
        author: "octo".to_string(),
        base_branch: "main".to_string(),
        is_new: false,
    }
}

#[async_trait::async_trait]
impl Forge for SyntheticForge {
    fn capabilities(&self) -> braid_git::forge_capabilities::ForgeCapabilities {
        braid_git::forge_capabilities::ForgeCapabilities::all()
    }

    async fn repo_info(&self, _repo: &ForgeRepoRef) -> Result<ForgeRepoInfo, ForgeError> {
        Ok(ForgeRepoInfo {
            default_branch: "main".into(),
            html_url: "https://github.com/o/r".into(),
        })
    }
    async fn branch_checks(
        &self,
        _repo: &ForgeRepoRef,
        _branch: &str,
    ) -> Result<braid_git::forge::ChecksSummary, ForgeError> {
        Ok(braid_git::forge::ChecksSummary {
            state: "success".into(),
        })
    }
    async fn pull_requests(
        &self,
        _repo: &ForgeRepoRef,
        _branch: &str,
    ) -> Result<Vec<MergedPr>, ForgeError> {
        Ok((1..=5).map(receipt).collect())
    }
    async fn workflow_runs(
        &self,
        _repo: &ForgeRepoRef,
        _branch: &str,
    ) -> Result<Vec<braid_git::forge::ForgeWorkflowRun>, ForgeError> {
        Ok(Vec::new())
    }
    async fn issues(
        &self,
        _repo: &ForgeRepoRef,
    ) -> Result<Vec<braid_git::forge::ForgeIssue>, ForgeError> {
        Ok(Vec::new())
    }
}

/// The fixture forge does not implement PR create — the default body
/// answers `Unsupported` (M79 T3 capability honesty).
impl ForgePrCreate for SyntheticForge {}

fn main() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let repo = dir.path().join("r");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    let setup: [&[&str]; 6] = [
        &["init", "-b", "main"],
        &["config", "user.email", "demo@contextbraid.dev"],
        &["config", "user.name", "demo"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
        &["remote", "add", "origin", "https://github.com/o/r.git"],
    ];
    for args in setup {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()?;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let refresher = braid_git::forge_worker::ForgeRefresher::new(Arc::new(SyntheticForge));
        let receipt = refresher.refresh(&repo).await?;
        println!(
            "refresh: head {} carries {} receipts, ci {}",
            receipt.0,
            receipt.1.len(),
            receipt.2
        );
        Ok::<(), anyhow::Error>(())
    })?;
    let key: PathBuf = repo.clone();
    let key = key.to_string_lossy().into_owned();
    let cached = cached_pr_receipts(&key);
    println!(
        "last-good read: {:?} receipts; fresh={} stale={} (A1/A2 semantics)",
        cached.as_ref().map(|(_, prs, _)| prs.len()),
        receipts_fresh(&key),
        receipts_stale(&key)
    );
    Ok(())
}
