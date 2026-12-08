//! The forge-backed action verbs of the GitLab provider: the M78 T2 PR
//! actions (draft-marker strip, reviewer ids, auto-merge) and the M81 A2
//! re-run verb — the confirmation prompt is the caller's duty (INV-12).

use super::GitlabForge;
use crate::forge::{ForgeError, ForgePrActions, ForgeRepoRef};
use serde_json::Value;

/// The M78 T2 action verbs over the GitLab REST API (the forge-backed
/// subset; open/copy are client-side `web_url`). GitLab encodes draft
/// state in the MR title, so `mark_pr_ready` strips the marker; the
/// confirmation prompt is the caller's duty (INV-12).
#[async_trait::async_trait]
impl ForgePrActions for GitlabForge {
    /// Marks a draft MR ready for review (`PUT /merge_requests/{iid}` with
    /// the draft marker stripped from the title).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses the mutation.
    async fn mark_pr_ready(&self, repo: &ForgeRepoRef, number: u64) -> Result<(), ForgeError> {
        let current = self
            .http
            .get(&format!(
                "/projects/{}/merge_requests/{number}",
                Self::project_path(repo)
            ))
            .await?;
        let title = current
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let stripped = strip_draft_marker(&title);
        self.http
            .mutate(
                reqwest::Method::PUT,
                &format!(
                    "/projects/{}/merge_requests/{number}",
                    Self::project_path(repo)
                ),
                serde_json::json!({ "title": stripped }),
            )
            .await
            .map(|_| ())
    }

    /// Requests `reviewer` on the MR: GitLab's reviewers endpoint takes
    /// user ids, so the username resolves first (`GET /users?username=`)
    /// — an unknown reviewer surfaces as [`ForgeError::NotFound`].
    ///
    /// # Errors
    ///
    /// Returns the provider error when the lookup or the mutation fails.
    async fn request_pr_review(
        &self,
        repo: &ForgeRepoRef,
        number: u64,
        reviewer: &str,
    ) -> Result<(), ForgeError> {
        let users = self
            .http
            .get(&format!("/users?username={reviewer}"))
            .await?;
        let user_id = users
            .as_array()
            .and_then(|rows| rows.first())
            .and_then(|user| user.get("id"))
            .and_then(Value::as_i64)
            .ok_or_else(|| ForgeError::NotFound(reviewer.to_string()))?;
        self.http
            .mutate(
                reqwest::Method::POST,
                &format!(
                    "/projects/{}/merge_requests/{number}/reviewers",
                    Self::project_path(repo)
                ),
                serde_json::json!({ "reviewer_ids": [user_id] }),
            )
            .await
            .map(|_| ())
    }

    /// Enables auto-merge (`PUT /merge_requests/{iid}/merge` with
    /// `merge_when_pipeline_succeeds`); `squash` and `ff` map onto the
    /// corresponding GitLab merge options, everything else onto a plain
    /// merge.
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses the mutation.
    async fn enable_pr_auto_merge(
        &self,
        repo: &ForgeRepoRef,
        number: u64,
        merge_method: &str,
    ) -> Result<(), ForgeError> {
        self.http
            .mutate(
                reqwest::Method::PUT,
                &format!(
                    "/projects/{}/merge_requests/{number}/merge",
                    Self::project_path(repo)
                ),
                serde_json::json!({
                    "merge_when_pipeline_succeeds": true,
                    "squash": merge_method == "squash",
                    "ff": merge_method == "ff" || merge_method == "rebase",
                }),
            )
            .await
            .map(|_| ())
    }
}

/// The M81 A2 re-run verb over the `ForgeRunActions` seam: GitLab's
/// pipeline retry re-runs failed jobs. A 403 means the token lacks the
/// `api` scope and surfaces as [`ForgeError::Auth`] — one actionable
/// re-auth signal, never a retry loop.
#[async_trait::async_trait]
impl crate::forge::ForgeRunActions for GitlabForge {
    /// Re-runs the failed jobs of one pipeline (`POST
    /// /pipelines/{id}/retry`, M81 A2).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses the mutation.
    async fn rerun_failed_jobs(&self, repo: &ForgeRepoRef, run_id: u64) -> Result<(), ForgeError> {
        self.http
            .mutate(
                reqwest::Method::POST,
                &format!(
                    "/projects/{}/pipelines/{run_id}/retry",
                    Self::project_path(repo)
                ),
                serde_json::json!({}),
            )
            .await
            .map(|_| ())
    }
}

/// Strips a GitLab draft title marker (`Draft:`, `Draft`, `WIP:`,
/// `[Draft]`, `[WIP]`) from a MR title; an unmarked title comes back
/// unchanged.
#[must_use]
fn strip_draft_marker(title: &str) -> String {
    const MARKERS: [&str; 5] = ["Draft: ", "Draft ", "WIP: ", "[Draft]", "[WIP]"];
    let trimmed = title.trim_start();
    for marker in MARKERS {
        if let Some(rest) = trimmed.strip_prefix(marker) {
            return rest.trim_start().to_string();
        }
    }
    title.to_string()
}
