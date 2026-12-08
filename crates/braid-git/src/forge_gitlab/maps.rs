//! The recorded-fixture mapping surface of the GitLab provider (M78 T2):
//! the pure `map_*` functions the conformance battery, the provider suite
//! and the `forge_gitlab_criterion` bench pin — every GitLab payload shape
//! normalized onto the model vocabulary in one place.

use super::{GitlabForge, JOBS_PAGE_SIZE, PAGE_SIZE};
use crate::forge::{ForgePullRequest, ForgeWorkflowRun, PrMergeState, PrReviewDecision, PrState};
use serde_json::Value;

impl GitlabForge {
    /// Maps a recorded `/pipelines/{id}/jobs` page onto the typed job list
    /// (M81 T1): GitLab's `failed` job status sets the flag; everything
    /// else is honestly not-failed (INV-15).
    #[must_use]
    pub fn map_jobs(body: &Value) -> Vec<crate::forge_runs::ForgeRunJob> {
        body.as_array().map_or_else(Vec::new, |jobs| {
            jobs.iter()
                .take(usize::try_from(JOBS_PAGE_SIZE).unwrap_or(100))
                .filter_map(|job| {
                    Some(crate::forge_runs::ForgeRunJob {
                        name: job.get("name")?.as_str()?.to_string(),
                        html_url: job.get("web_url")?.as_str()?.to_string(),
                        failed: job.get("status").and_then(Value::as_str) == Some("failed"),
                    })
                })
                .collect()
        })
    }

    /// The GitLab commit-status vocabulary onto the dashboard rollup
    /// (M73 `ChecksSummary`): terminal failures collapse to `failure`,
    /// active states to `pending`, `skipped` to `neutral`, absence stays
    /// empty.
    #[must_use]
    pub fn map_commit_status_state(raw: &str) -> String {
        match raw {
            "success" => "success".to_string(),
            "failed" | "canceled" => "failure".to_string(),
            "running" | "pending" | "preparing" => "pending".to_string(),
            "skipped" => "neutral".to_string(),
            _ => String::new(),
        }
    }

    /// T2 normalization: a GitLab pipeline lifecycle state onto the GitHub
    /// run `status` vocabulary the [`Forge`] trait answers.
    #[must_use]
    pub fn map_pipeline_status_to_run_status(raw: &str) -> String {
        match raw {
            "success" | "failed" | "canceled" | "skipped" => "completed".to_string(),
            "running" => "in_progress".to_string(),
            // `preparing` and `pending` have not started any job yet.
            "preparing" | "pending" => "queued".to_string(),
            _ => String::new(),
        }
    }

    /// T2 normalization: a GitLab pipeline lifecycle state onto the GitHub
    /// `conclusion` vocabulary (`""` while the run is active).
    #[must_use]
    pub fn map_pipeline_status_to_conclusion(raw: &str) -> String {
        match raw {
            "success" => "success".to_string(),
            "failed" => "failure".to_string(),
            "canceled" => "cancelled".to_string(),
            "skipped" => "skipped".to_string(),
            _ => String::new(),
        }
    }

    /// Maps a recorded `/pipelines` page onto normalized
    /// [`ForgeWorkflowRun`] rows (the conformance fixture surface, and the
    /// M81 monitor's input shape).
    #[must_use]
    pub fn map_pipelines_to_runs(body: &Value) -> Vec<ForgeWorkflowRun> {
        body.as_array().map_or_else(Vec::new, |pipelines| {
            pipelines
                .iter()
                .take(usize::try_from(PAGE_SIZE).unwrap_or(10))
                .filter_map(|pipeline| {
                    let status = pipeline.get("status")?.as_str()?.to_string();
                    Some(ForgeWorkflowRun {
                        id: u64::try_from(pipeline.get("id")?.as_i64()?).ok()?,
                        // A GitLab pipeline row carries no workflow name;
                        // the `ref` (the branch the pipeline ran for) is the
                        // honest display name.
                        name: pipeline
                            .get("ref")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        status: Self::map_pipeline_status_to_run_status(&status),
                        conclusion: Self::map_pipeline_status_to_conclusion(&status),
                        html_url: pipeline.get("web_url")?.as_str()?.to_string(),
                    })
                })
                .collect()
        })
    }

    /// Maps a recorded merged-`/merge_requests` page onto the dashboard
    /// receipt shape (M77 T2 fields: merge time, author, base branch —
    /// absent fields stay honestly empty/zero). The `state=merged` query
    /// already narrows the rows, so a merged MR whose timestamp the forge
    /// omitted still answers with `merged_at_ms: 0` — honest absence, not
    /// a dropped receipt.
    #[must_use]
    pub fn map_merged_mrs(body: &Value, receipts_limit: usize) -> Vec<braid_model::MergedPr> {
        body.as_array().map_or_else(Vec::new, |mrs| {
            mrs.iter()
                .take(receipts_limit)
                .filter_map(|mr| {
                    Some(braid_model::MergedPr {
                        number: u64::try_from(mr.get("iid")?.as_i64()?).ok()?,
                        title: mr.get("title")?.as_str()?.to_string(),
                        url: mr.get("web_url")?.as_str()?.to_string(),
                        merged_at_ms: mr
                            .get("merged_at")
                            .and_then(Value::as_str)
                            .and_then(crate::forge_github::parse_rfc3339_utc_ms)
                            .unwrap_or(0),
                        author: mr
                            .get("author")
                            .and_then(|author| author.get("username"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        base_branch: mr
                            .get("target_branch")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        is_new: false,
                    })
                })
                .collect()
        })
    }

    /// Maps one recorded `/merge_requests` row onto the typed model (T2:
    /// MR ↔ PR). The lifecycle: GitLab's `opened` is a draft exactly when
    /// the row says so, `merged`/`closed` are terminal; the merge status
    /// vocabulary (`detailed_merge_status`, legacy `merge_status` fallback)
    /// maps honestly — everything unmapped stays unknown (INV-15).
    #[must_use]
    pub fn map_mr_row_to_pull_request(row: &Value) -> Option<ForgePullRequest> {
        let number = u64::try_from(row.get("iid")?.as_i64()?).ok()?;
        let title = row.get("title")?.as_str()?.to_string();
        let html_url = row.get("web_url")?.as_str()?.to_string();
        let state = match row.get("state").and_then(Value::as_str) {
            Some("merged") => PrState::Merged,
            Some("closed") => PrState::Closed,
            Some("opened" | "locked") => {
                if row.get("draft").and_then(Value::as_bool) == Some(true) {
                    PrState::Draft
                } else {
                    PrState::Open
                }
            }
            _ => return None,
        };
        let merge_state = match row
            .get("detailed_merge_status")
            .and_then(Value::as_str)
            .or_else(|| row.get("merge_status").and_then(Value::as_str))
        {
            Some("mergeable" | "can_be_merged") => PrMergeState::Mergeable,
            Some("conflict" | "cannot_be_merged") => PrMergeState::Conflicting,
            _ => PrMergeState::Unknown,
        };
        let labels = row
            .get("labels")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |labels| {
                labels
                    .iter()
                    .filter_map(|label| label.as_str())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            });
        let requested_reviewers =
            row.get("reviewer")
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |reviewers| {
                    reviewers
                        .iter()
                        .filter_map(|reviewer| reviewer.get("username").and_then(Value::as_str))
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                });
        let head_branch = row
            .get("source_branch")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        Some(ForgePullRequest {
            number,
            title,
            html_url,
            state,
            review_decision: None, // resolved by the caller from approvals
            requested_reviewers,
            unresolved_comment_threads: None, // resolved by the caller
            merge_state,
            labels,
            head_branch,
        })
    }

    /// Maps the approvals document onto the aggregated decision (M78 T1):
    /// GitLab's approvals API has no "changes requested" concept, so an
    /// unanswered approval is honestly [`PrReviewDecision::ReviewRequired`]
    /// — never a guess (INV-15).
    #[must_use]
    pub fn map_approvals_decision(body: &Value) -> Option<PrReviewDecision> {
        let approved = body.get("approved").and_then(Value::as_bool)?;
        Some(if approved {
            PrReviewDecision::Approved
        } else {
            PrReviewDecision::ReviewRequired
        })
    }

    /// Counts unresolved review threads from a recorded
    /// `/discussions` page: a thread counts when it carries a resolvable
    /// note that is not resolved (GitLab resolves per note; the caller
    /// surfaces `None` when the read fails — honest absence, INV-15).
    #[must_use]
    pub fn map_discussions_unresolved(body: &Value) -> Option<u32> {
        let discussions = body.as_array()?;
        let unresolved = discussions
            .iter()
            .filter(|discussion| {
                discussion
                    .get("notes")
                    .and_then(Value::as_array)
                    .is_some_and(|notes| {
                        notes.iter().any(|note| {
                            note.get("resolvable").and_then(Value::as_bool) == Some(true)
                                && note.get("resolved").and_then(Value::as_bool) != Some(true)
                        })
                    })
            })
            .count();
        u32::try_from(unresolved).ok()
    }
}
