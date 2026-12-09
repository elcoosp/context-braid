//! Mechanical M1 A3 split from `forge_gitea.rs` (the source-file budget, `docs/milestones/M1.md` A3); public paths are unchanged — the mappings stay associated functions of [`GiteaForge`].

use super::{GiteaForge, PAGE_SIZE};
use crate::forge::{
    CiState, FailingCheck, ForgeIssue, ForgeIssueState, ForgePullRequest, ForgeWorkflowRun,
    PrMergeState, PrReviewDecision, PrState,
};
use crate::forge_http::parse_rfc3339_utc_ms;
use serde_json::Value;

impl GiteaForge {
    // ------------------------------------------------------------------
    // Pure fixture mappings (T2: recorded shapes → model vocabulary)
    // ------------------------------------------------------------------

    /// The Gitea combined commit-status vocabulary onto the dashboard
    /// rollup (M73 `ChecksSummary`): `warning` is honest — not success.
    #[must_use]
    pub fn map_combined_status_state(raw: &str) -> String {
        match raw {
            "success" => "success".to_string(),
            "failure" | "error" => "failure".to_string(),
            "pending" | "warning" => "pending".to_string(),
            _ => String::new(),
        }
    }

    /// The typed CI state of a combined-status answer (M75 T2); a status
    /// Gitea carries that the vocabulary does not know stays `Unknown`
    /// (INV-15).
    #[must_use]
    pub fn combined_status_state(raw: &str) -> CiState {
        match raw {
            "success" => CiState::Success,
            "failure" | "error" => CiState::Failure,
            "pending" | "warning" => CiState::Pending,
            _ => CiState::Unknown,
        }
    }

    /// Maps the recorded status page onto the failing checks (the
    /// `failure`/`error` contexts; `target_url` is the deep link).
    #[must_use]
    pub fn map_failing_contexts(body: &Value) -> Vec<FailingCheck> {
        body.as_array().map_or_else(Vec::new, |rows| {
            rows.iter()
                .filter(|row| {
                    matches!(
                        row.get("status").and_then(Value::as_str),
                        Some("failure" | "error")
                    )
                })
                .filter_map(|row| {
                    Some(FailingCheck {
                        name: row.get("context")?.as_str()?.to_string(),
                        html_url: row
                            .get("target_url")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    })
                })
                .collect()
        })
    }

    /// Maps a recorded closed-`/pulls` page onto the dashboard receipts,
    /// keeping only the rows the forge reports as merged (a closed-but-
    /// unmerged PR is not a receipt).
    #[must_use]
    pub fn map_merged_pulls(body: &Value, receipts_limit: usize) -> Vec<braid_model::MergedPr> {
        body.as_array().map_or_else(Vec::new, |rows| {
            rows.iter()
                .filter(|row| row.get("merged").and_then(Value::as_bool) == Some(true))
                .take(receipts_limit)
                .filter_map(|row| {
                    Some(braid_model::MergedPr {
                        number: u64::try_from(row.get("number")?.as_i64()?).ok()?,
                        title: row.get("title")?.as_str()?.to_string(),
                        url: row.get("html_url")?.as_str()?.to_string(),
                        merged_at_ms: row
                            .get("merged_at")
                            .and_then(Value::as_str)
                            .and_then(parse_rfc3339_utc_ms)
                            .unwrap_or_default(),
                        author: row
                            .get("user")
                            .and_then(|u| u.get("login"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        base_branch: row
                            .get("base")
                            .and_then(|b| b.get("ref"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        // The daemon marks it at assembly (M77 T3).
                        is_new: false,
                    })
                })
                .collect()
        })
    }

    /// Maps the recorded open-`/pulls` row for the checked-out branch onto
    /// the typed PR snapshot: Gitea answers `mergeable` (bool), the review
    /// decision needs the reviews sub-read, and the thread-resolution
    /// count is not exposed (honest `None`, INV-15).
    #[must_use]
    pub fn map_pull_request(row: &Value) -> Option<ForgePullRequest> {
        Some(ForgePullRequest {
            number: u64::try_from(row.get("number")?.as_i64()?).ok()?,
            title: row.get("title")?.as_str()?.to_string(),
            html_url: row.get("html_url")?.as_str()?.to_string(),
            state: if row.get("draft").and_then(Value::as_bool) == Some(true) {
                PrState::Draft
            } else {
                PrState::Open
            },
            // The reviews sub-read decides; without it the decision stays
            // honestly absent (the caller fills it in, INV-15).
            review_decision: None,
            requested_reviewers: row
                .get("requested_reviewers")
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |rows| {
                    rows.iter()
                        .filter_map(|r| r.get("login").and_then(Value::as_str).map(str::to_string))
                        .collect()
                }),
            unresolved_comment_threads: None,
            merge_state: match row.get("mergeable").and_then(Value::as_bool) {
                Some(true) => PrMergeState::Mergeable,
                Some(false) => PrMergeState::Conflicting,
                None => PrMergeState::Unknown,
            },
            labels: row
                .get("labels")
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |rows| {
                    rows.iter()
                        .filter_map(|l| l.get("name").and_then(Value::as_str).map(str::to_string))
                        .collect()
                }),
            head_branch: row.get("head_ref")?.as_str()?.to_string(),
        })
    }

    /// The Gitea review state vocabulary onto the aggregated decision (M76
    /// T1): `APPROVED` decides approved, `REQUEST_CHANGES` decides
    /// changes-requested, comments decide nothing.
    #[must_use]
    pub fn review_decision_from_reviews(body: &Value) -> Option<PrReviewDecision> {
        let rows = body.as_array()?;
        if rows
            .iter()
            .any(|r| r.get("state").and_then(Value::as_str) == Some("APPROVED"))
        {
            return Some(PrReviewDecision::Approved);
        }
        if rows
            .iter()
            .any(|r| r.get("state").and_then(Value::as_str) == Some("REQUEST_CHANGES"))
        {
            return Some(PrReviewDecision::ChangesRequested);
        }
        Some(PrReviewDecision::ReviewRequired)
    }

    /// Maps a recorded `/actions/runs` page onto normalized run rows (T2:
    /// Gitea's GitHub-compatible Actions vocabulary).
    #[must_use]
    pub fn map_runs(body: &Value) -> Vec<ForgeWorkflowRun> {
        body.get("workflow_runs")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |rows| {
                rows.iter()
                    .take(usize::try_from(PAGE_SIZE).unwrap_or(10))
                    .filter_map(|row| {
                        let status = row.get("status")?.as_str()?;
                        let conclusion = row
                            .get("conclusion")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        Some(ForgeWorkflowRun {
                            id: u64::try_from(row.get("id")?.as_i64()?).ok()?,
                            name: row
                                .get("display_title")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            status: Self::map_run_status(status),
                            conclusion: Self::map_run_conclusion(status, &conclusion),
                            html_url: row
                                .get("html_url")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                        })
                    })
                    .collect()
            })
    }

    /// The Gitea Actions run lifecycle onto the GitHub `status` vocabulary
    /// (T2): terminal states complete, `running` stays in progress.
    #[must_use]
    pub fn map_run_status(raw: &str) -> String {
        match raw {
            "success" | "failure" | "cancelled" | "skipped" | "neutral" => "completed".to_string(),
            "running" => "in_progress".to_string(),
            "queued" | "waiting" | "pending" | "blocked" => "queued".to_string(),
            _ => String::new(),
        }
    }

    /// The Gitea Actions run lifecycle onto the GitHub `conclusion`
    /// vocabulary (`""` while the run is active).
    #[must_use]
    pub fn map_run_conclusion(status: &str, conclusion: &str) -> String {
        match status {
            "success" | "failure" | "cancelled" | "skipped" | "neutral" => conclusion.to_string(),
            _ => String::new(),
        }
    }

    /// Maps a recorded `/actions/runs/{id}/jobs` page onto the typed job
    /// list (M81 T1): the `failure`/`cancelled` conclusions set the failed
    /// flag (INV-15: an active job is honestly not-failed).
    #[must_use]
    pub fn map_jobs(body: &Value) -> Vec<crate::forge_runs::ForgeRunJob> {
        body.get("jobs")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |rows| {
                rows.iter()
                    .filter_map(|job| {
                        let status = job
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        Some(crate::forge_runs::ForgeRunJob {
                            name: job.get("name")?.as_str()?.to_string(),
                            html_url: job
                                .get("html_url")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            failed: matches!(status, "failure" | "cancelled"),
                        })
                    })
                    .collect()
            })
    }

    /// Maps the recorded issues page onto the typed issue list.
    #[must_use]
    pub fn map_issues(body: &Value) -> Vec<ForgeIssue> {
        body.as_array().map_or_else(Vec::new, |rows| {
            rows.iter()
                .take(usize::try_from(PAGE_SIZE).unwrap_or(10))
                .filter_map(|row| {
                    Some(ForgeIssue {
                        number: u64::try_from(row.get("number")?.as_i64()?).ok()?,
                        title: row.get("title")?.as_str()?.to_string(),
                        html_url: row.get("html_url")?.as_str()?.to_string(),
                        // The endpoint filters `state=open` (M80: the list
                        // vocabulary carries the field when present).
                        state: row
                            .get("state")
                            .and_then(Value::as_str)
                            .and_then(ForgeIssueState::parse)
                            .unwrap_or(ForgeIssueState::Open),
                    })
                })
                .collect()
        })
    }
}
