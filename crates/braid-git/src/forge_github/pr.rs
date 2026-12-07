//! The M76 PR-awareness provider half (`docs/milestones/M76.md`): the
//! branch→PR query (T1) and the PR action verbs (T2), split out of
//! `forge_github.rs` to keep both files inside the M1 A3 source budget.
//!
//! Roadmap contracts pinned by `tests/pr_awareness.rs`:
//! - **T1** — "Query PR by head branch; expose title, number, draft state,
//!   review decision, requested reviewers, unresolved threads count,
//!   mergeable state, labels."
//! - **T2** — "Add actions: open PR, copy URL, mark ready, request review
//!   (confirmation), enable auto-merge where permitted." Open/copy are
//!   client-side (`html_url`); the forge-backed mutations live here.
//! - **T4** — the list GET rides the shared conditional-GET machinery
//!   (`ETag`/304, budget-free revalidation); the sub-resource calls
//!   (reviews, GraphQL threads) re-fetch on their own.

use crate::forge::{
    ForgeError, ForgePrActions, ForgePullRequest, ForgeRepoRef, PrMergeState, PrReviewDecision,
    PrState,
};
use serde_json::Value;
use std::collections::HashMap;

/// The GraphQL read for review-thread resolution (M76 T1): one round trip
/// per PR fetch; a forge that answers nothing leaves the count honestly
/// absent (`None`, INV-15).
const REVIEW_THREADS_QUERY: &str = "query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){pullRequest(number:$number){reviewThreads(first:100){nodes{isResolved}}}}}";

/// One mutation request: budget gate → concurrency permit → bearer token →
/// JSON body → typed status mapping (the `raw_get` taxonomy applied to the
/// action verbs; a success body may be empty, which parses as `null`).
async fn mutate(
    forge: &super::GithubForge,
    method: reqwest::Method,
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
    let mut request = forge.http.request(method, &url);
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
            reqwest::StatusCode::UNAUTHORIZED => ForgeError::Auth,
            reqwest::StatusCode::NOT_FOUND => ForgeError::NotFound(url.clone()),
            reqwest::StatusCode::FORBIDDEN | reqwest::StatusCode::TOO_MANY_REQUESTS => {
                ForgeError::RateLimit {
                    retry_after_secs: None,
                }
            }
            _ => ForgeError::Network(format!("unexpected status {status}")),
        });
    };
    drop(permit);
    outcome.ok_or_else(|| ForgeError::Protocol("success without a body".into()))
}

/// Maps the review rows onto the aggregated decision (M76 T1, GitHub's
/// documented semantics): the *last* review per user decides, a dismissed
/// review removes its author's vote, and comment-only reviews decide
/// nothing — an empty result is `ReviewRequired`, never a guess.
fn review_decision_from_rows(rows: &[Value]) -> PrReviewDecision {
    let mut last_by_user: HashMap<String, String> = HashMap::new();
    for row in rows {
        let Some(login) = row
            .get("user")
            .and_then(|user| user.get("login"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let state = row
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        last_by_user.insert(login.to_string(), state);
    }
    let mut approved = false;
    let mut changes_requested = false;
    for state in last_by_user.values() {
        match state.as_str() {
            "APPROVED" => approved = true,
            "CHANGES_REQUESTED" => changes_requested = true,
            _ => {}
        }
    }
    if changes_requested {
        PrReviewDecision::ChangesRequested
    } else if approved {
        PrReviewDecision::Approved
    } else {
        PrReviewDecision::ReviewRequired
    }
}

/// Counts the unresolved review threads through the GraphQL read (M76 T1):
/// `None` when the forge does not expose thread resolution or the answer
/// does not carry the expected shape (honest absence, INV-15).
async fn unresolved_thread_count(
    forge: &super::GithubForge,
    repo: &ForgeRepoRef,
    number: u64,
) -> Option<u32> {
    let body = serde_json::json!({
        "query": REVIEW_THREADS_QUERY,
        "variables": {
            "owner": repo.owner,
            "name": repo.repo,
            "number": number,
        },
    });
    let answer = mutate(forge, reqwest::Method::POST, "/graphql", body)
        .await
        .ok()?;
    let nodes = answer
        .get("data")?
        .get("repository")?
        .get("pullRequest")?
        .get("reviewThreads")?
        .get("nodes")?
        .as_array()?;
    let unresolved = nodes
        .iter()
        .filter(|node| node.get("isResolved").and_then(Value::as_bool) != Some(true))
        .count();
    u32::try_from(unresolved).ok()
}

/// Maps one `/pulls` row onto the typed model (M76 T1). The lifecycle:
/// `closed` + `merged_at` is merged, `closed` without it is closed, an open
/// row is a draft exactly when GitHub says so. The mergeable vocabulary is
/// GitHub's `mergeable_state`; everything unmapped stays honestly unknown
/// (INV-15 — branch protection is not a conflict).
fn row_to_pull_request(row: &Value) -> Option<ForgePullRequest> {
    let number = u64::try_from(row.get("number")?.as_i64()?).ok()?;
    let title = row.get("title")?.as_str()?.to_string();
    let html_url = row.get("html_url")?.as_str()?.to_string();
    let state = match (
        row.get("state").and_then(Value::as_str),
        row.get("merged_at").and_then(Value::as_str).is_some(),
        row.get("draft").and_then(Value::as_bool),
    ) {
        (Some("closed"), true, _) => PrState::Merged,
        (Some("closed"), false, _) => PrState::Closed,
        (_, _, Some(true)) => PrState::Draft,
        _ => PrState::Open,
    };
    let merge_state = match row.get("mergeable_state").and_then(Value::as_str) {
        Some("clean") => PrMergeState::Mergeable,
        Some("dirty") => PrMergeState::Conflicting,
        _ => PrMergeState::Unknown,
    };
    let labels = row
        .get("labels")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |labels| {
            labels
                .iter()
                .filter_map(|label| label.get("name").and_then(Value::as_str))
                .map(str::to_string)
                .collect::<Vec<_>>()
        });
    let requested_reviewers = row
        .get("requested_reviewers")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |reviewers| {
            reviewers
                .iter()
                .filter_map(|reviewer| reviewer.get("login").and_then(Value::as_str))
                .map(str::to_string)
                .collect::<Vec<_>>()
        });
    let head_branch = row
        .get("head")
        .and_then(|head| head.get("ref"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    Some(ForgePullRequest {
        number,
        title,
        html_url,
        state,
        review_decision: None, // resolved by the caller from the reviews read
        requested_reviewers,
        unresolved_comment_threads: None, // resolved by the caller
        merge_state,
        labels,
        head_branch,
    })
}

/// The branch→PR query (M76 T1): one conditional list GET
/// (`head={owner}:{branch}`, all states so merged/closed PRs answer too),
/// then the two sub-resource reads for the decision and the thread count.
/// `Ok(None)` when the branch carries no PR — honest absence.
pub(crate) async fn pull_request_for_branch(
    forge: &super::GithubForge,
    repo: &ForgeRepoRef,
    branch: &str,
) -> Result<Option<ForgePullRequest>, ForgeError> {
    let body = forge
        .get(&format!(
            "/repos/{}/{}/pulls?head={}:{}&state=all&sort=updated&direction=desc&per_page={}",
            repo.owner,
            repo.repo,
            repo.owner,
            branch,
            super::PAGE_SIZE
        ))
        .await?;
    let Some(row) = body
        .as_array()
        .and_then(|rows| rows.first())
        .and_then(row_to_pull_request)
    else {
        return Ok(None);
    };
    let reviews = forge
        .get(&format!(
            "/repos/{}/{}/pulls/{}/reviews",
            repo.owner, repo.repo, row.number
        ))
        .await;
    let review_decision = match &reviews {
        Ok(rows) => rows.as_array().map(|rows| review_decision_from_rows(rows)),
        // The decision rides the reviews read; a forge that refuses it
        // leaves the field honestly absent (INV-15).
        Err(_) => None,
    };
    let unresolved_comment_threads = unresolved_thread_count(forge, repo, row.number).await;
    Ok(Some(ForgePullRequest {
        review_decision,
        unresolved_comment_threads,
        ..row
    }))
}

/// The M76 T2 action verbs (the forge-backed subset; open/copy are
/// client-side `html_url`). The confirmation prompt is the caller's duty
/// (INV-12): every verb here changes forge state.
#[async_trait::async_trait]
impl ForgePrActions for super::GithubForge {
    /// Marks a draft PR ready for review (`PATCH /pulls/{n}`).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses the mutation.
    async fn mark_pr_ready(&self, repo: &ForgeRepoRef, number: u64) -> Result<(), ForgeError> {
        mutate(
            self,
            reqwest::Method::PATCH,
            &format!("/repos/{}/{}/pulls/{number}", repo.owner, repo.repo),
            serde_json::json!({ "draft": false }),
        )
        .await
        .map(|_| ())
    }

    /// Requests `reviewer` on the PR (`POST …/requested_reviewers`).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses the mutation.
    async fn request_pr_review(
        &self,
        repo: &ForgeRepoRef,
        number: u64,
        reviewer: &str,
    ) -> Result<(), ForgeError> {
        mutate(
            self,
            reqwest::Method::POST,
            &format!(
                "/repos/{}/{}/pulls/{number}/requested_reviewers",
                repo.owner, repo.repo
            ),
            serde_json::json!({ "reviewers": [reviewer] }),
        )
        .await
        .map(|_| ())
    }

    /// Enables auto-merge with `merge_method` (`PUT …/auto-merge`).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses the mutation (a
    /// conflicting branch surfaces as the typed network error, 409).
    async fn enable_pr_auto_merge(
        &self,
        repo: &ForgeRepoRef,
        number: u64,
        merge_method: &str,
    ) -> Result<(), ForgeError> {
        mutate(
            self,
            reqwest::Method::PUT,
            &format!(
                "/repos/{}/{}/pulls/{number}/auto-merge",
                repo.owner, repo.repo
            ),
            serde_json::json!({ "merge_method": merge_method }),
        )
        .await
        .map(|_| ())
    }
}
