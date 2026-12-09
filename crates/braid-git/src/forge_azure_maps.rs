//! Mechanical M1 A3 split from `forge_azure.rs` (the source-file budget, `docs/milestones/M1.md` A3); public paths are unchanged — the mappings stay associated functions of [`AzureDevOpsForge`].

use crate::forge::{
    FailingCheck, ForgePullRequest, ForgeWorkflowRun, PrMergeState, PrReviewDecision, PrState,
};
use crate::forge_azure::{AzureDevOpsForge, PAGE_SIZE};
use crate::forge_http::parse_rfc3339_utc_ms;
use serde_json::Value;

impl AzureDevOpsForge {
    // ------------------------------------------------------------------
    // Pure fixture mappings (T2: recorded shapes → model vocabulary)
    // ------------------------------------------------------------------

    /// The Azure commit-status rollup (M73 `ChecksSummary`): `error` and
    /// `failed` decide, active states keep the branch pending — an empty
    /// page stays empty (honest "no checks", INV-15).
    #[must_use]
    pub fn rollup_statuses(body: &Value) -> String {
        let states: Vec<&str> =
            body.get("value")
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |rows| {
                    rows.iter()
                        .filter_map(|row| row.get("state").and_then(Value::as_str))
                        .collect()
                });
        if states.is_empty() {
            return String::new();
        }
        if states.iter().any(|s| *s == "failed" || *s == "error") {
            return "failure".to_string();
        }
        if states
            .iter()
            .any(|s| *s == "inProgress" || *s == "notStarted")
        {
            return "pending".to_string();
        }
        "success".to_string()
    }

    /// Maps the recorded status page onto the failing checks (the
    /// `failed`/`error` contexts; the context name is the check name).
    #[must_use]
    pub fn map_failing_contexts(body: &Value) -> Vec<FailingCheck> {
        body.get("value")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |rows| {
                rows.iter()
                    .filter(|row| {
                        matches!(
                            row.get("state").and_then(Value::as_str),
                            Some("failed" | "error")
                        )
                    })
                    .filter_map(|row| {
                        Some(FailingCheck {
                            name: row
                                .get("context")
                                .and_then(|c| c.get("name"))
                                .and_then(Value::as_str)?
                                .to_string(),
                            html_url: String::new(),
                        })
                    })
                    .collect()
            })
    }

    /// Maps a recorded completed-`/pullrequests` page onto the dashboard
    /// receipts (M77 T2 fields): the PR deep link rides the repository
    /// `webUrl` (`{webUrl}/pullrequest/{id}`), the merge timestamp is the
    /// `closedDate`.
    #[must_use]
    pub fn map_completed_prs(body: &Value, receipts_limit: usize) -> Vec<braid_model::MergedPr> {
        body.get("value")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |rows| {
                rows.iter()
                    .take(receipts_limit)
                    .filter_map(|row| {
                        let number = u64::try_from(row.get("pullRequestId")?.as_i64()?).ok()?;
                        let web_url = row
                            .get("repository")
                            .and_then(|r| r.get("webUrl"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .trim_end_matches('/')
                            .to_string();
                        Some(braid_model::MergedPr {
                            number,
                            title: row.get("title")?.as_str()?.to_string(),
                            url: format!("{web_url}/pullrequest/{number}"),
                            merged_at_ms: row
                                .get("closedDate")
                                .and_then(Value::as_str)
                                .and_then(parse_rfc3339_utc_ms)
                                .unwrap_or_default(),
                            author: row
                                .get("closedBy")
                                .and_then(|b| b.get("displayName"))
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            base_branch: row
                                .get("targetRefName")
                                .and_then(Value::as_str)
                                .and_then(|refs| refs.strip_prefix("refs/heads/"))
                                .unwrap_or_default()
                                .to_string(),
                            // The daemon marks it at assembly (M77 T3).
                            is_new: false,
                        })
                    })
                    .collect()
            })
    }

    /// Maps the recorded active-`/pullrequests` row onto the typed PR
    /// snapshot: reviewer votes decide (`10` approved, `-10` rejected /
    /// `-5` waiting-for-author), `mergeStatus` decides mergeability and
    /// the thread count is not exposed (honest `None`, INV-15).
    #[must_use]
    pub fn map_active_pr(row: &Value) -> Option<ForgePullRequest> {
        let reviewers = row.get("reviewers").and_then(Value::as_array);
        let approved = reviewers.is_some_and(|rows| {
            rows.iter()
                .any(|r| r.get("vote").and_then(Value::as_i64) == Some(10))
        });
        let rejected = reviewers.is_some_and(|rows| {
            rows.iter()
                .any(|r| matches!(r.get("vote").and_then(Value::as_i64), Some(-10 | -5)))
        });
        let review_decision = if approved {
            Some(PrReviewDecision::Approved)
        } else if rejected {
            Some(PrReviewDecision::ChangesRequested)
        } else {
            Some(PrReviewDecision::ReviewRequired)
        };
        let number = u64::try_from(row.get("pullRequestId")?.as_i64()?).ok()?;
        let web_url = row
            .get("repository")
            .and_then(|r| r.get("webUrl"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim_end_matches('/')
            .to_string();
        Some(ForgePullRequest {
            number,
            title: row.get("title")?.as_str()?.to_string(),
            html_url: format!("{web_url}/pullrequest/{number}"),
            state: if row.get("isDraft").and_then(Value::as_bool) == Some(true) {
                PrState::Draft
            } else {
                PrState::Open
            },
            review_decision,
            requested_reviewers: reviewers.map_or_else(Vec::new, |rows| {
                rows.iter()
                    .filter(|r| r.get("vote").and_then(Value::as_i64) == Some(0))
                    .filter_map(|r| {
                        r.get("displayName")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .collect()
            }),
            unresolved_comment_threads: None,
            merge_state: match row.get("mergeStatus").and_then(Value::as_str) {
                Some("succeeded") => PrMergeState::Mergeable,
                Some("conflicts") => PrMergeState::Conflicting,
                _ => PrMergeState::Unknown,
            },
            labels: row
                .get("labels")
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |rows| {
                    rows.iter()
                        .filter_map(|l| l.get("name").and_then(Value::as_str).map(str::to_string))
                        .collect()
                }),
            head_branch: row
                .get("sourceRefName")
                .and_then(Value::as_str)
                .and_then(|refs| refs.strip_prefix("refs/heads/"))
                .unwrap_or_default()
                .to_string(),
        })
    }

    /// Maps a recorded `/build/builds` page onto normalized run rows (T2:
    /// builds ↔ check suite).
    #[must_use]
    pub fn map_builds_to_runs(body: &Value) -> Vec<ForgeWorkflowRun> {
        body.get("value")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |rows| {
                rows.iter()
                    .take(usize::try_from(PAGE_SIZE).unwrap_or(10))
                    .filter_map(|row| {
                        let status = row.get("status")?.as_str()?.to_string();
                        let result = row
                            .get("result")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        Some(ForgeWorkflowRun {
                            id: u64::try_from(row.get("id")?.as_i64()?).ok()?,
                            name: row
                                .get("definition")
                                .and_then(|d| d.get("name"))
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            status: Self::map_build_status(&status, &result),
                            conclusion: Self::map_build_result(&status, &result),
                            html_url: row
                                .get("links")
                                .and_then(|l| l.get("web"))
                                .and_then(|w| w.get("href"))
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                        })
                    })
                    .collect()
            })
    }

    /// The build lifecycle onto the GitHub run `status` vocabulary (T2).
    #[must_use]
    pub fn map_build_status(status: &str, _result: &str) -> String {
        match status {
            "completed" => "completed".to_string(),
            "inProgress" => "in_progress".to_string(),
            "notStarted" | "queued" | "postponed" => "queued".to_string(),
            _ => String::new(),
        }
    }

    /// The build result onto the GitHub `conclusion` vocabulary (`""`
    /// while the build is active).
    #[must_use]
    pub fn map_build_result(status: &str, result: &str) -> String {
        match status {
            "completed" => match result {
                "succeeded" => "success".to_string(),
                "failed" => "failure".to_string(),
                "canceled" => "cancelled".to_string(),
                "partiallySucceeded" => "neutral".to_string(),
                _ => String::new(),
            },
            _ => String::new(),
        }
    }

    /// Maps the build timeline onto the typed job list (M81 T1): the
    /// failed `Task` records carry their names; the timeline exposes no
    /// per-task deep link (honest empty URL).
    #[must_use]
    pub fn map_timeline_jobs(body: &Value) -> Vec<crate::forge_runs::ForgeRunJob> {
        body.get("records")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |rows| {
                rows.iter()
                    .filter(|row| row.get("type").and_then(Value::as_str) == Some("Task"))
                    .filter(|row| row.get("result").and_then(Value::as_str) == Some("failed"))
                    .filter_map(|row| {
                        Some(crate::forge_runs::ForgeRunJob {
                            name: row.get("name")?.as_str()?.to_string(),
                            html_url: String::new(),
                            failed: true,
                        })
                    })
                    .collect()
            })
    }
}
