//! M75 (`docs/milestones/M75.md`): the branch-CI hot paths (INV-16) — the
//! check-runs document → `BranchCi` mapping the forge worker runs per
//! refresh, and the M75 T1 cache lookup the dashboard performs per repo per
//! render. A bench never panics (workspace lints deny `expect`/`panic!`).

use braid_git::ForgePrCreate;
use braid_git::forge::ForgeRepoRef;
use braid_git::forge_worker::CiCache;
use criterion::{Criterion, criterion_group, criterion_main};
use std::sync::Arc;
use std::time::Duration;

/// A check-runs document in the shape GitHub answers for a busy branch: ten
/// completed runs plus one queued, two of them failing (M75 A2 payload).
fn check_runs_document() -> serde_json::Value {
    serde_json::json!({
        "head_sha": "abc1234def56789012345678901234567890abcd",
        "check_runs": [
            {"name": "build", "status": "completed", "conclusion": "success", "html_url": "https://ci/build"},
            {"name": "lint", "status": "completed", "conclusion": "failure", "html_url": "https://ci/lint"},
            {"name": "tests", "status": "completed", "conclusion": "failure", "html_url": "https://ci/tests"},
            {"name": "docs", "status": "completed", "conclusion": "neutral", "html_url": "https://ci/docs"},
            {"name": "release", "status": "completed", "conclusion": "skipped", "html_url": "https://ci/release"},
            {"name": "lint-wasm", "status": "completed", "conclusion": "success", "html_url": "https://ci/wasm"},
            {"name": "fmt", "status": "completed", "conclusion": "success", "html_url": "https://ci/fmt"},
            {"name": "deny", "status": "completed", "conclusion": "success", "html_url": "https://ci/deny"},
            {"name": "audit", "status": "completed", "conclusion": "success", "html_url": "https://ci/audit"},
            {"name": "e2e", "status": "completed", "conclusion": "success", "html_url": "https://ci/e2e"},
            {"name": "deploy", "status": "in_progress", "conclusion": null, "html_url": "https://ci/deploy"}
        ]
    })
}

/// A [`Forge`] double whose `branch_ci` parses the fixed document — the
/// mapping cost dominates, the HTTP is not under test.
struct MappingForge;

#[async_trait::async_trait]
impl braid_git::forge::Forge for MappingForge {
    fn capabilities(&self) -> braid_git::forge_capabilities::ForgeCapabilities {
        braid_git::forge_capabilities::ForgeCapabilities::all()
    }

    async fn repo_info(
        &self,
        _repo: &ForgeRepoRef,
    ) -> Result<braid_git::forge::ForgeRepoInfo, braid_git::forge::ForgeError> {
        Ok(braid_git::forge::ForgeRepoInfo {
            default_branch: "main".to_string(),
            html_url: "https://github.com/o/r".to_string(),
        })
    }

    async fn branch_checks(
        &self,
        _repo: &ForgeRepoRef,
        _branch: &str,
    ) -> Result<braid_git::forge::ChecksSummary, braid_git::forge::ForgeError> {
        Ok(braid_git::forge::ChecksSummary {
            state: "pending".to_string(),
        })
    }

    async fn branch_ci(
        &self,
        _repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<braid_git::forge::BranchCi, braid_git::forge::ForgeError> {
        // The provider's mapping, exercised on the synthetic document.
        let body = check_runs_document();
        let runs = body
            .get("check_runs")
            .and_then(serde_json::Value::as_array)
            .map_or_else(Vec::new, Vec::clone);
        let mut has_pending = false;
        let mut has_success = false;
        let mut failing_checks = Vec::new();
        for run in &runs {
            let status = run
                .get("status")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            if status != "completed" {
                has_pending = true;
                continue;
            }
            let conclusion = run
                .get("conclusion")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            match braid_git::forge::CiState::parse(conclusion) {
                braid_git::forge::CiState::Failure => {
                    failing_checks.push(braid_git::forge::FailingCheck {
                        name: run
                            .get("name")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        html_url: run
                            .get("html_url")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    });
                }
                braid_git::forge::CiState::Success => has_success = true,
                _ => {}
            }
        }
        let state = if has_pending {
            braid_git::forge::CiState::Pending
        } else if !failing_checks.is_empty() {
            braid_git::forge::CiState::Failure
        } else if has_success {
            braid_git::forge::CiState::Success
        } else {
            braid_git::forge::CiState::Neutral
        };
        Ok(braid_git::forge::BranchCi {
            branch: branch.to_string(),
            state,
            head_sha: body
                .get("head_sha")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string(),
            failing_checks,
        })
    }

    async fn pull_requests(
        &self,
        _repo: &ForgeRepoRef,
        _branch: &str,
    ) -> Result<Vec<braid_model::MergedPr>, braid_git::forge::ForgeError> {
        Ok(Vec::new())
    }

    async fn workflow_runs(
        &self,
        _repo: &ForgeRepoRef,
        _branch: &str,
    ) -> Result<Vec<braid_git::forge::ForgeWorkflowRun>, braid_git::forge::ForgeError> {
        Ok(Vec::new())
    }

    async fn issues(
        &self,
        _repo: &ForgeRepoRef,
    ) -> Result<Vec<braid_git::forge::ForgeIssue>, braid_git::forge::ForgeError> {
        Ok(Vec::new())
    }
}

/// The fixture forge does not implement PR create — the default body
/// answers `Unsupported` (M79 T3 capability honesty).
impl ForgePrCreate for MappingForge {}

fn bench_ci_mapping(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap_or_else(|_err| std::process::exit(1));
    let forge = Arc::new(MappingForge);
    let repo = ForgeRepoRef {
        host: "github.com".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
    };
    c.bench_function("m75_branch_ci_mapping", |b| {
        b.iter(|| {
            // The refresh path through a real M75 cache (mapping + store)
            // plus the dashboard's cache read — the per-refresh cost the
            // daemon pays per repository per cycle.
            runtime.block_on(async {
                let cache = CiCache::new(
                    Duration::from_secs(30),
                    Duration::from_secs(300),
                    Duration::from_secs(300),
                );
                cache
                    .refresh(
                        "bench-repo",
                        &repo,
                        "feature/x",
                        &(Arc::clone(&forge) as Arc<dyn braid_git::forge::Forge>),
                    )
                    .await
                    .unwrap_or_else(|_err| std::process::exit(1));
                cache.get("bench-repo", "feature/x").is_some()
            })
        });
    });
}

criterion_group!(benches, bench_ci_mapping);
criterion_main!(benches);
