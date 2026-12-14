//! The in-repo synthetic `Forge` provider the battery self-check runs
//! against (kept next to the shared battery it exercises — the M1 A3
//! mechanical split from `forge_conformance.rs`, the source-file budget,
//! `docs/milestones/M1.md` A3): every declared capability is answered
//! in-memory (no HTTP), and the error branches are typed — the same
//! provider-neutral outcomes the fixture-backed suites assert.

use super::{CiState, Forge, ForgeError, ForgeRepoRef, PrMergeState, PrReviewDecision, PrState};
use braid_git::ForgePrCreate;
use braid_git::forge::{
    BranchCi, ChecksSummary, FailingCheck, ForgeIssue, ForgeIssueState, ForgePullRequest,
    ForgeRepoInfo, ForgeWorkflowRun,
};
use braid_git::forge_capabilities::ForgeCapabilities;
use braid_model::MergedPr;

/// Every declared capability is answered in-memory; the branch vocabulary
/// is the battery's (`racy` queued, `broken` failing, `empty` absent,
/// `auth-branch`/`nf-branch`/`rl-branch` typed errors).
pub struct SyntheticForge;

#[async_trait::async_trait]
impl Forge for SyntheticForge {
    fn capabilities(&self) -> ForgeCapabilities {
        ForgeCapabilities::all()
    }

    async fn repo_info(&self, _repo: &ForgeRepoRef) -> Result<ForgeRepoInfo, ForgeError> {
        Ok(ForgeRepoInfo {
            default_branch: "main".to_string(),
            html_url: "https://synthetic.test/o/r".to_string(),
        })
    }

    async fn branch_checks(
        &self,
        _repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<ChecksSummary, ForgeError> {
        match branch {
            "auth-branch" => Err(ForgeError::Auth),
            "nf-branch" => Err(ForgeError::NotFound("synthetic".to_string())),
            "rl-branch" => Err(ForgeError::RateLimit {
                retry_after_secs: Some(17),
            }),
            _ => Ok(ChecksSummary {
                state: "success".to_string(),
            }),
        }
    }

    async fn branch_ci(&self, _repo: &ForgeRepoRef, branch: &str) -> Result<BranchCi, ForgeError> {
        let (state, failing) = if branch == "racy" {
            (CiState::Pending, Vec::new())
        } else {
            (
                CiState::Failure,
                vec![
                    FailingCheck {
                        name: "lint".to_string(),
                        html_url: "https://synthetic.test/o/r/lint".to_string(),
                    },
                    FailingCheck {
                        name: "tests".to_string(),
                        html_url: "https://synthetic.test/o/r/tests".to_string(),
                    },
                ],
            )
        };
        Ok(BranchCi {
            branch: branch.to_string(),
            state,
            head_sha: "abc123".to_string(),
            failing_checks: failing,
        })
    }

    async fn pull_requests(
        &self,
        _repo: &ForgeRepoRef,
        _branch: &str,
    ) -> Result<Vec<MergedPr>, ForgeError> {
        Ok(vec![MergedPr {
            number: 7,
            title: "feat: trunk rollup".to_string(),
            url: "https://synthetic.test/o/r/pull/7".to_string(),
            merged_at_ms: super::receipt_merged_at_ms(),
            author: "alice".to_string(),
            base_branch: "main".to_string(),
            // The daemon marks it at assembly (M77 T3).
            is_new: false,
        }])
    }

    async fn pull_request_for_branch(
        &self,
        _repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<Option<ForgePullRequest>, ForgeError> {
        if branch == "empty" {
            return Ok(None);
        }
        Ok(Some(ForgePullRequest {
            number: 8,
            title: "Draft: fix thing".to_string(),
            html_url: "https://synthetic.test/o/r/pull/8".to_string(),
            state: PrState::Draft,
            review_decision: Some(PrReviewDecision::Approved),
            requested_reviewers: vec!["bob".to_string()],
            unresolved_comment_threads: Some(1),
            merge_state: PrMergeState::Mergeable,
            labels: vec!["bug".to_string(), "ci".to_string()],
            head_branch: branch.to_string(),
        }))
    }

    async fn workflow_runs(
        &self,
        _repo: &ForgeRepoRef,
        _branch: &str,
    ) -> Result<Vec<ForgeWorkflowRun>, ForgeError> {
        Ok(vec![
            ForgeWorkflowRun {
                id: 9001,
                name: "CI".to_string(),
                status: "completed".to_string(),
                conclusion: "success".to_string(),
                html_url: "https://synthetic.test/o/r/run/9001".to_string(),
            },
            ForgeWorkflowRun {
                id: 9004,
                name: "CI".to_string(),
                status: "in_progress".to_string(),
                conclusion: String::new(),
                html_url: "https://synthetic.test/o/r/run/9004".to_string(),
            },
        ])
    }

    async fn issues(&self, _repo: &ForgeRepoRef) -> Result<Vec<ForgeIssue>, ForgeError> {
        Ok(vec![ForgeIssue {
            number: 3,
            title: "crash on empty".to_string(),
            html_url: "https://synthetic.test/o/r/issues/3".to_string(),
            state: ForgeIssueState::Open,
        }])
    }

    async fn issue(&self, _repo: &ForgeRepoRef, number: u64) -> Result<ForgeIssue, ForgeError> {
        if number != 3 {
            return Err(ForgeError::NotFound(format!("issue {number}")));
        }
        Ok(ForgeIssue {
            number,
            title: "crash on empty".to_string(),
            html_url: "https://synthetic.test/o/r/issues/3".to_string(),
            state: ForgeIssueState::Open,
        })
    }
}
/// The fixture forge does not implement PR create — the default body
/// answers `Unsupported` (M79 T3 capability honesty).
impl ForgePrCreate for SyntheticForge {}
