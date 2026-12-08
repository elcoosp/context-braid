//! The async Gitea/Forgejo provider (M79 T1, `docs/milestones/M79.md`):
//! `gitea`/`forgejo`-labelled hosts and codeberg.org behind the M73
//! [`Forge`] seam, riding the shared [`crate::forge_http`] transport. The
//! pure fixture mappings live next to the provider so the conformance
//! battery and the `forge_providers_criterion` bench pin them.
//!
//! Plan contracts (quoted for plan-fidelity) — **T1** "Implement providers
//! behind the same trait with feature flags and capability reporting":
//! Gitea declares the full vocabulary (M79's Gitea preset); **T2**
//! "Contract tests via recorded fixtures": every mapping below is pinned
//! by `tests/forge_conformance.rs` and `tests/forge_providers.rs` against
//! the recorded API v1 shapes (combined commit statuses, Actions runs,
//! review states).
//!
//! Auth (T1 token chain): an access token rides `Authorization: Bearer`,
//! resolved from the vault (M74) when supplied and `GITEA_TOKEN`
//! otherwise.

use crate::forge::{
    BranchCi, ChecksSummary, CiState, FailingCheck, Forge, ForgeError, ForgeIssue,
    ForgePullRequest, ForgeRepoInfo, ForgeRepoRef, ForgeWorkflowRun, PrMergeState,
    PrReviewDecision, PrState,
};
use crate::forge_capabilities::gitea_capabilities;
use crate::forge_github::ForgeConfig;
use crate::forge_http::{ForgeHttp, TokenHeader, parse_rfc3339_utc_ms};
use crate::vault::{ForgeVault, ResolvedCredential};
use serde_json::Value;

/// Page size for list endpoints (bounded payloads, INV-13) — the M73
/// convention.
pub(crate) const PAGE_SIZE: u32 = 10;

/// The Gitea/Forgejo REST v1 provider (M79 T1). One instance per API host
/// (`https://{host}/api/v1` root); cheap to share behind an `Arc`.
pub struct GiteaForge {
    http: ForgeHttp,
    /// M77 T2 convention: how many merged receipts one refresh carries.
    receipts_limit: usize,
}

impl GiteaForge {
    /// A provider for `base` (an API root prefix, e.g.
    /// `https://gitea.acme.dev/api/v1` or a mock's `http://127.0.0.1:port`)
    /// with the default config and the `GITEA_TOKEN` chain.
    #[must_use]
    pub fn new(base: &str) -> Self {
        Self::with_config(base, &ForgeConfig::default())
    }

    /// A provider with explicit knobs (tests, per-host vault accounts).
    #[must_use]
    pub fn with_config(base: &str, config: &ForgeConfig) -> Self {
        Self::with_token(base, config, resolve_gitea_chain(None))
    }

    /// A provider with an explicit credential (tests, per-host vault
    /// accounts). Tokens ride `Authorization: Bearer`.
    #[must_use]
    pub fn with_token(
        base: &str,
        config: &ForgeConfig,
        credential: Option<ResolvedCredential>,
    ) -> Self {
        Self {
            http: ForgeHttp::new(base, config, credential, TokenHeader::Bearer),
            receipts_limit: config.receipts_limit,
        }
    }

    /// Requests consumed within the current budget window (A3 evidence).
    #[must_use]
    pub fn budget_used(&self) -> u32 {
        self.http.budget_used()
    }

    /// The credential this provider resolves (M74 T4 evidence).
    #[must_use]
    pub fn resolved_credential(&self) -> Option<ResolvedCredential> {
        self.http.resolved_credential()
    }

    /// The URL-encoded owner/repo path (the shared M78 encoder).
    #[must_use]
    pub fn repo_path(repo: &ForgeRepoRef) -> String {
        format!(
            "{}/{}",
            crate::forge_gitlab::percent_encode(&repo.owner),
            crate::forge_gitlab::percent_encode(&repo.repo)
        )
    }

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
                    })
                })
                .collect()
        })
    }
}

/// The pure Gitea token chain (the M73 T4 shape): the vault resolution
/// happens in [`resolve_gitea_chain`]; the environment candidate is
/// `GITEA_TOKEN`.
#[must_use]
pub fn pick_gitea_token(gitea_token: Option<&str>) -> Option<String> {
    gitea_token
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// The live Gitea token chain: vault account first (when a vault is
/// supplied), then `GITEA_TOKEN`.
#[must_use]
pub fn resolve_gitea_chain(vault: Option<&ForgeVault>) -> Option<ResolvedCredential> {
    if let Some(vault) = vault
        && let Ok(Some(stored)) = vault.account_token()
        && !stored.access_token.trim().is_empty()
    {
        return Some(ResolvedCredential {
            // Cloned, not moved: the typed handle zeroizes on drop (M74
            // T1), so the stored token stays owned by the vault document.
            token: stored.access_token.clone(),
            source: crate::vault::CredentialSource::Vault,
        });
    }
    let token = std::env::var("GITEA_TOKEN").ok();
    pick_gitea_token(token.as_deref()).map(|token| ResolvedCredential {
        token,
        source: crate::vault::CredentialSource::EnvVar("GITEA_TOKEN"),
    })
}

#[async_trait::async_trait]
impl Forge for GiteaForge {
    fn capabilities(&self) -> crate::forge_capabilities::ForgeCapabilities {
        gitea_capabilities()
    }

    async fn repo_info(&self, repo: &ForgeRepoRef) -> Result<ForgeRepoInfo, ForgeError> {
        let body = self
            .http
            .get(&format!("/repos/{}", Self::repo_path(repo)))
            .await?;
        let default_branch = body
            .get("default_branch")
            .and_then(Value::as_str)
            .ok_or_else(|| ForgeError::Protocol("missing default_branch".into()))?
            .to_string();
        let html_url = body
            .get("html_url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        Ok(ForgeRepoInfo {
            default_branch,
            html_url,
        })
    }

    async fn branch_checks(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<ChecksSummary, ForgeError> {
        // A2: the branch rides the path; the combined status endpoint is
        // the rollup vocabulary the dashboard renders.
        let body = self
            .http
            .get(&format!(
                "/repos/{}/commits/{branch}/status",
                Self::repo_path(repo)
            ))
            .await?;
        let state = body
            .get("status")
            .and_then(Value::as_str)
            .map_or_else(String::new, Self::map_combined_status_state);
        Ok(ChecksSummary { state })
    }

    /// The typed branch-level CI (M75 shapes): the combined status
    /// decides, the failing contexts carry their names and URLs; a ref
    /// with no status reports [`CiState::Unknown`] — never a silent guess
    /// (INV-15).
    async fn branch_ci(&self, repo: &ForgeRepoRef, branch: &str) -> Result<BranchCi, ForgeError> {
        let body = self
            .http
            .get(&format!(
                "/repos/{}/commits/{branch}/status",
                Self::repo_path(repo)
            ))
            .await?;
        let raw_state = body
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if raw_state.is_empty() {
            return Ok(BranchCi {
                branch: branch.to_string(),
                state: CiState::Unknown,
                head_sha: String::new(),
                failing_checks: Vec::new(),
            });
        }
        let state = Self::combined_status_state(raw_state);
        let failing_checks = if state == CiState::Failure {
            body.get("statuses")
                .map_or_default(Self::map_failing_contexts)
        } else {
            Vec::new()
        };
        Ok(BranchCi {
            branch: branch.to_string(),
            state,
            head_sha: body
                .get("sha")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            failing_checks,
        })
    }

    async fn pull_requests(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<Vec<braid_model::MergedPr>, ForgeError> {
        let body = self
            .http
            .get(&format!(
                "/repos/{}/pulls?state=closed&target_branch={branch}&sort=recentupdate&limit={}",
                Self::repo_path(repo),
                self.receipts_limit
            ))
            .await?;
        Ok(Self::map_merged_pulls(&body, self.receipts_limit))
    }

    /// The branch→PR query: Gitea answers the open rows and the provider
    /// keeps the checked-out branch's head ref (a bounded page, INV-13);
    /// the review decision rides the reviews sub-read.
    async fn pull_request_for_branch(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<Option<ForgePullRequest>, ForgeError> {
        let body = self
            .http
            .get(&format!(
                "/repos/{}/pulls?state=open&limit={PAGE_SIZE}",
                Self::repo_path(repo)
            ))
            .await?;
        let row = body
            .as_array()
            .and_then(|rows| {
                rows.iter()
                    .find(|row| row.get("head_ref").and_then(Value::as_str) == Some(branch))
            })
            .and_then(Self::map_pull_request);
        let Some(mut pr) = row else {
            return Ok(None);
        };
        let reviews = self
            .http
            .get(&format!(
                "/repos/{}/pulls/{}/reviews",
                Self::repo_path(repo),
                pr.number
            ))
            .await;
        pr.review_decision = reviews
            .ok()
            .and_then(|body| Self::review_decision_from_reviews(&body));
        Ok(Some(pr))
    }

    /// Gitea Actions are the workflow runs (T2: Actions ↔ check suite).
    async fn workflow_runs(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<Vec<ForgeWorkflowRun>, ForgeError> {
        let body = self
            .http
            .get(&format!(
                "/repos/{}/actions/runs?branch={branch}&limit={PAGE_SIZE}",
                Self::repo_path(repo)
            ))
            .await?;
        Ok(Self::map_runs(&body))
    }

    /// The jobs of one Actions run (M81 T1): names, URLs and the failed
    /// flag; log bodies are never fetched — that stays user-initiated.
    async fn workflow_run_jobs(
        &self,
        repo: &ForgeRepoRef,
        run_id: u64,
    ) -> Result<Vec<crate::forge_runs::ForgeRunJob>, ForgeError> {
        let body = self
            .http
            .get(&format!(
                "/repos/{}/actions/runs/{run_id}/jobs",
                Self::repo_path(repo)
            ))
            .await?;
        Ok(Self::map_jobs(&body))
    }

    async fn issues(&self, repo: &ForgeRepoRef) -> Result<Vec<ForgeIssue>, ForgeError> {
        let body = self
            .http
            .get(&format!(
                "/repos/{}/issues?state=open&type=issues&limit={PAGE_SIZE}",
                Self::repo_path(repo)
            ))
            .await?;
        Ok(Self::map_issues(&body))
    }
}

/// The M79 T1 action verbs over the Gitea API v1 (the forge-backed
/// subset; open/copy are client-side `html_url`). Gitea encodes draft
/// state in the title, so `mark_pr_ready` strips the marker — the M78
/// GitLab convention; the confirmation prompt is the caller's duty
/// (INV-12).
#[async_trait::async_trait]
impl crate::forge::ForgePrActions for GiteaForge {
    /// Marks a draft PR ready for review (`PATCH /repos/{o}/{r}/pulls/{n}`
    /// with the draft marker stripped from the title).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses the mutation.
    async fn mark_pr_ready(&self, repo: &ForgeRepoRef, number: u64) -> Result<(), ForgeError> {
        let current = self
            .http
            .get(&format!("/repos/{}/pulls/{number}", Self::repo_path(repo)))
            .await?;
        let title = current
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        self.http
            .mutate(
                reqwest::Method::PATCH,
                &format!("/repos/{}/pulls/{number}", Self::repo_path(repo)),
                serde_json::json!({ "title": strip_draft_marker(&title) }),
            )
            .await
            .map(|_| ())
    }

    /// Requests `reviewer` on the PR
    /// (`POST /repos/{o}/{r}/pulls/{n}/requested_reviewers`).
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
        self.http
            .mutate(
                reqwest::Method::POST,
                &format!(
                    "/repos/{}/pulls/{number}/requested_reviewers",
                    Self::repo_path(repo)
                ),
                serde_json::json!({ "reviewers": [reviewer] }),
            )
            .await
            .map(|_| ())
    }

    /// Schedules the auto-merge (`POST /repos/{o}/{r}/pulls/{n}/merge`
    /// with `merge_when_checks_succeed`); the merge style maps from the
    /// shared `merge_method` vocabulary, everything else onto a plain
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
                reqwest::Method::POST,
                &format!("/repos/{}/pulls/{number}/merge", Self::repo_path(repo)),
                serde_json::json!({
                    "merge_when_checks_succeed": true,
                    "merge_style": match merge_method {
                        "rebase" | "squash" | "rebase-merge" | "fast-forward-only" => merge_method,
                        _ => "merge",
                    },
                }),
            )
            .await
            .map(|_| ())
    }
}

/// The M81 A2 re-run verb over the `ForgeRunActions` seam: Gitea's
/// `POST /actions/runs/{id}/rerun-failed-jobs` re-runs the failed jobs of
/// one run. A 403 means the token lacks the Actions scope and surfaces as
/// [`ForgeError::Auth`] — one actionable re-auth signal, never a retry
/// loop.
#[async_trait::async_trait]
impl crate::forge::ForgeRunActions for GiteaForge {
    /// Re-runs the failed jobs of one run (`POST
    /// /repos/{o}/{r}/actions/runs/{id}/rerun-failed-jobs`).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses the mutation
    /// (`Auth` on 403 — the token scope is insufficient).
    async fn rerun_failed_jobs(&self, repo: &ForgeRepoRef, run_id: u64) -> Result<(), ForgeError> {
        self.http
            .mutate(
                reqwest::Method::POST,
                &format!(
                    "/repos/{}/actions/runs/{run_id}/rerun-failed-jobs",
                    Self::repo_path(repo)
                ),
                serde_json::json!({}),
            )
            .await
            .map(|_| ())
    }
}

/// Strips a draft title marker (`Draft:`, `Draft`, `WIP:`, `[Draft]`,
/// `[WIP]`) from a PR title; an unmarked title comes back unchanged (the
/// M78 GitLab convention — Gitea's draft flag rides the title too).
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
