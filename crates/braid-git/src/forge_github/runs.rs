//! The M81 workflow-run seams for GitHub (`docs/milestones/M81.md`): the
//! jobs fetch for one run (T1: "fetch failing job names and log excerpt
//! URLs; never download logs without user action") and the re-run action
//! verb (A2: "Re-run action works with proper token scopes and handles 403
//! gracefully").
//!
//! The 403 mapping is the deliberate difference from the M76 `mutate`
//! helper: GitHub answers 403 for a token that lacks the `workflow` scope,
//! which is an actionable re-auth signal (`ForgeError::Auth`), not a
//! secondary rate limit — the cockpit renders one prompt, never a retry
//! loop.

use super::PAGE_SIZE;
use crate::forge::{ForgeError, ForgeRepoRef, ForgeRunActions, ForgeWorkflowRun};
use crate::forge_runs::ForgeRunJob;
use serde_json::Value;

/// One mutation with the M81 scope semantics: budget gate → concurrency
/// permit → bearer token → JSON body → typed status mapping (403 →
/// [`ForgeError::Auth`], the A2 contract).
async fn mutate_run(
    forge: &super::GithubForge,
    path: &str,
    body: Value,
) -> Result<Value, ForgeError> {
    let url = format!("{}{}", forge.base, path);
    forge.check_budget()?;
    let permit = forge
        .permits
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| ForgeError::Protocol("concurrency semaphore closed".into()))?;
    let mut request = forge.http.request(reqwest::Method::POST, &url);
    if let Some(token) = &forge.token {
        request = request.bearer_auth(token);
    }
    let response = request.json(&body).send().await.map_err(|err| {
        if err.is_timeout() {
            ForgeError::Timeout
        } else {
            ForgeError::Network(err.to_string())
        }
    })?;
    let status = response.status();
    forge.record_usage();
    let outcome = if status.is_success() {
        let text = response
            .text()
            .await
            .map_err(|err| ForgeError::Protocol(err.to_string()))?;
        Some(if text.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).map_err(|err| ForgeError::Protocol(err.to_string()))?
        })
    } else {
        return Err(match status {
            reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN => ForgeError::Auth,
            reqwest::StatusCode::NOT_FOUND => ForgeError::NotFound(url.clone()),
            reqwest::StatusCode::TOO_MANY_REQUESTS => ForgeError::RateLimit {
                retry_after_secs: None,
            },
            _ => ForgeError::Network(format!("unexpected status {status}")),
        });
    };
    drop(permit);
    outcome.ok_or_else(|| ForgeError::Protocol("success without a body".into()))
}

/// The recorded `/actions/runs` page mapping (the M73 `workflow_runs`
/// read; the `Forge` impl in the parent module calls it).
/// Maps a recorded `/actions/runs/{id}/jobs` page onto the typed job list
/// (T1): an in-progress or queued job is not a failure — only terminal
/// failure conclusions set the flag (INV-15: honest state).
#[must_use]
pub fn map_jobs(body: &Value) -> Vec<ForgeRunJob> {
    body.get("jobs")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |jobs| {
            jobs.iter()
                .take(100)
                .filter_map(|job| {
                    let conclusion = job.get("conclusion").and_then(Value::as_str);
                    Some(ForgeRunJob {
                        name: job.get("name")?.as_str()?.to_string(),
                        html_url: job.get("html_url")?.as_str()?.to_string(),
                        failed: conclusion == Some("failure"),
                    })
                })
                .collect()
        })
}

/// The M81 A2 re-run verb over the `ForgeRunActions` seam (the jobs read
/// override lives in the parent module's `Forge` impl).
#[async_trait::async_trait]
impl ForgeRunActions for super::GithubForge {
    /// Re-runs only the failed jobs of one run (M81 A2). A 403 surfaces as
    /// [`ForgeError::Auth`] — the token lacks the `workflow` scope.
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses the mutation.
    async fn rerun_failed_jobs(&self, repo: &ForgeRepoRef, run_id: u64) -> Result<(), ForgeError> {
        mutate_run(
            self,
            &format!(
                "/repos/{}/{}/actions/runs/{run_id}/rerun-failed-jobs",
                repo.owner, repo.repo
            ),
            serde_json::json!({}),
        )
        .await
        .map(|_| ())
    }
}

/// Maps a recorded `/actions/runs` page onto typed runs (the M73 T1
/// mapping, moved here with the M81 run seams; the `Forge` impl calls it).
pub(crate) fn map_workflow_runs(body: &Value) -> Vec<ForgeWorkflowRun> {
    body.get("workflow_runs")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |runs| {
            runs.iter()
                .take(usize::try_from(PAGE_SIZE).unwrap_or(10))
                .filter_map(|run| {
                    Some(ForgeWorkflowRun {
                        id: u64::try_from(run.get("id")?.as_i64()?).ok()?,
                        name: run.get("name")?.as_str()?.to_string(),
                        status: run.get("status")?.as_str()?.to_string(),
                        conclusion: run
                            .get("conclusion")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        html_url: run.get("html_url")?.as_str()?.to_string(),
                    })
                })
                .collect()
        })
}
