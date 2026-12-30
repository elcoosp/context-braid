//! M73 T4/A2 pins: gh credential source and default-branch refresher.

use braid_git::ForgePrCreate;
use braid_git::forge::{Forge, ForgeError, ForgeRepoRef};
use std::sync::Arc;

/// M73 T4: `gh auth token` as an optional credential source — the gh CLI
/// config file (`hosts.yml`) is read as data (never executed, never
/// spawned), and the env wins when present.
#[test]
fn gh_hosts_config_supplies_the_token() {
    assert_eq!(
        braid_git::forge::parse_gh_hosts_token(
            "github.com:\n    git_protocol: https\n    oauth_token: ghp_demo\n    user: o\n"
        )
        .as_deref(),
        Some("ghp_demo"),
        "the oauth_token line is the credential source"
    );
    assert_eq!(
        braid_git::forge::parse_gh_hosts_token("github.com:\n    user: o\n"),
        None
    );
}

/// M73 A2 at the refresher level: the H-031 cache receives the DEFAULT
/// branch's CI (a `trunk` repo shows its rollup, not a hard-wired `main`).
#[tokio::test]
async fn refresher_uses_the_default_branch() -> anyhow::Result<()> {
    use braid_git::forge::{ChecksSummary, ForgeIssue, ForgeRepoInfo, ForgeWorkflowRun};

    struct FakeForge;
    #[async_trait::async_trait]
    impl Forge for FakeForge {
        fn capabilities(&self) -> braid_git::forge_capabilities::ForgeCapabilities {
            braid_git::forge_capabilities::ForgeCapabilities::all()
        }

        async fn repo_info(&self, _repo: &ForgeRepoRef) -> Result<ForgeRepoInfo, ForgeError> {
            Ok(ForgeRepoInfo {
                default_branch: "trunk".into(),
                html_url: "https://github.com/o/r".into(),
            })
        }
        async fn branch_checks(
            &self,
            _repo: &ForgeRepoRef,
            branch: &str,
        ) -> Result<ChecksSummary, ForgeError> {
            assert_eq!(
                branch, "trunk",
                "the default branch is queried, never `main`"
            );
            Ok(ChecksSummary {
                state: "success".into(),
            })
        }
        async fn pull_requests(
            &self,
            _repo: &ForgeRepoRef,
            branch: &str,
        ) -> Result<Vec<braid_model::MergedPr>, ForgeError> {
            assert_eq!(branch, "trunk");
            Ok(vec![braid_model::MergedPr {
                number: 1,
                title: "feat: merged".into(),
                url: "https://github.com/o/r/1".into(),
                merged_at_ms: 0,
                author: String::new(),
                base_branch: String::new(),
                is_new: false,
            }])
        }
        async fn workflow_runs(
            &self,
            _repo: &ForgeRepoRef,
            _branch: &str,
        ) -> Result<Vec<ForgeWorkflowRun>, ForgeError> {
            Ok(Vec::new())
        }
        async fn issues(&self, _repo: &ForgeRepoRef) -> Result<Vec<ForgeIssue>, ForgeError> {
            Ok(Vec::new())
        }
    }

    /// The fixture forge does not implement PR create — the default body
    /// answers `Unsupported` (M79 T3 capability honesty).
    impl ForgePrCreate for FakeForge {}

    let dir = tempfile::tempdir()?;
    let repo = dir.path().join("r");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    let steps: [&[&str]; 6] = [
        &["init", "-b", "main"],
        &["config", "user.email", "ci@contextbraid.dev"],
        &["config", "user.name", "CI"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
        &["remote", "add", "origin", "https://github.com/o/r.git"],
    ];
    for args in steps {
        let out = tokio::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .await?;
        anyhow::ensure!(out.status.success(), "git {args:?} failed");
    }

    let refresher = braid_git::forge_worker::ForgeRefresher::new(Arc::new(FakeForge));
    let receipt = refresher.refresh(&repo).await?;
    assert_eq!(receipt.2, "success", "the trunk CI rollup travels");

    let cached = braid_git::forge_worker::cached_pr_receipts(&repo.to_string_lossy());
    let Some((sha, prs, ci)) = cached else {
        anyhow::bail!("the H-031 cache must carry the fresh receipt");
    };
    assert!(!sha.is_empty(), "HEAD sha cached");
    assert_eq!(prs.len(), 1, "the merged receipt cached");
    assert_eq!(ci, "success", "the default-branch CI cached");
    Ok(())
}
