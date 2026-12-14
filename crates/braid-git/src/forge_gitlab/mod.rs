//! The async GitLab provider (M78, `docs/milestones/M78.md`): GitLab.com
//! and self-managed instances behind the M73 [`Forge`] seam, riding the
//! shared [`crate::forge_http`] transport. The pure fixture mappings live
//! in [`maps`], the forge-backed action verbs in [`actions`] — the M1 A3
//! source budget keeps each file cohesive and small.
//!
//! Plan contracts pinned by `tests/forge_conformance.rs` and
//! `tests/forge_gitlab.rs`:
//! - **T1** — "Implement GitLab REST/GraphQL for pipelines, merge
//!   requests, default branch, approvals; token or OAuth device flow;
//!   custom base URLs." PATs ride `PRIVATE-TOKEN`, device-flow tokens
//!   `Authorization: Bearer`; the token chain mirrors M73's (`GITLAB_TOKEN`
//!   then `GITLAB_ACCESS_TOKEN`), with the M74 vault account per host.
//! - **T2** — "Normalize concepts (MR ↔ PR, pipeline ↔ check suite) in the
//!   model": pipeline statuses normalize onto the GitHub
//!   `status`/`conclusion` pair, MR lifecycle onto the PR vocabulary.
//! - **A2** — "Self-managed instance with a custom CA is supported."
//!   ([`GitlabForge::with_custom_ca`]).

use crate::forge::{
    BranchCi, ChecksSummary, CiState, FailingCheck, Forge, ForgeError, ForgeIssue, ForgeIssueState,
    ForgePullRequest, ForgeRepoInfo, ForgeRepoRef, ForgeWorkflowRun,
};
use crate::forge_github::ForgeConfig;
use crate::forge_http::{ForgeHttp, TokenHeader};
use crate::vault::{ForgeVault, ResolvedCredential};
use serde_json::Value;

/// Page size for list endpoints (bounded payloads, INV-13) — the M73
/// convention.
pub(crate) const PAGE_SIZE: u32 = 10;
/// The jobs page for one pipeline (M78 T1: failing job names ride the
/// branch-CI answer); bounded at 100 (INV-13) so a full stage list answers
/// in one round trip.
pub(crate) const JOBS_PAGE_SIZE: u32 = 100;

/// The GitLab REST provider (M78 T1). One instance per API host (GitLab.com
/// or a self-managed `/api/v4` root); cheap to share behind an `Arc`.
pub struct GitlabForge {
    http: ForgeHttp,
    /// M77 T2 convention: how many merged receipts one refresh carries.
    receipts_limit: usize,
}

impl GitlabForge {
    /// A provider for `base` (an API root prefix, e.g.
    /// `https://gitlab.com/api/v4` or a mock's `http://127.0.0.1:port`)
    /// with the default config and the GitLab token chain.
    #[must_use]
    pub fn new(base: &str) -> Self {
        Self::with_config(base, &ForgeConfig::default())
    }

    /// A provider with explicit knobs (tests, self-managed deployments).
    /// The credential comes from the GitLab chain (M74 vault when supplied,
    /// then `GITLAB_TOKEN`, then `GITLAB_ACCESS_TOKEN`).
    #[must_use]
    pub fn with_config(base: &str, config: &ForgeConfig) -> Self {
        Self::with_token(base, config, resolve_gitlab_chain(None))
    }

    /// A provider with an explicit credential (`tests`, per-host vault
    /// accounts). PAT credentials ride `PRIVATE-TOKEN`.
    #[must_use]
    pub fn with_token(
        base: &str,
        config: &ForgeConfig,
        credential: Option<ResolvedCredential>,
    ) -> Self {
        Self {
            http: ForgeHttp::new(base, config, credential, TokenHeader::PrivateToken),
            receipts_limit: config.receipts_limit,
        }
    }

    /// A provider whose credential came from the OAuth device flow (M78
    /// T1): the token rides `Authorization: Bearer` per GitLab's OAuth
    /// semantics.
    #[must_use]
    pub fn with_oauth_token(base: &str, config: &ForgeConfig, token: &str) -> Self {
        Self {
            http: ForgeHttp::new(
                base,
                config,
                Some(ResolvedCredential {
                    token: token.to_string(),
                    source: crate::vault::CredentialSource::GitlabOauth,
                }),
                TokenHeader::Bearer,
            ),
            receipts_limit: config.receipts_limit,
        }
    }

    /// A provider for a self-managed instance whose TLS root is a private
    /// CA (M78 A2). The PEM is added as a trust root; an unparsable PEM
    /// surfaces as a typed error instead of silently downgrading the
    /// client.
    ///
    /// # Errors
    ///
    /// [`ForgeError::Protocol`] when `custom_ca` does not parse as a PEM
    /// certificate.
    pub fn with_custom_ca(
        base: &str,
        config: &ForgeConfig,
        custom_ca: Option<&str>,
        credential: Option<ResolvedCredential>,
    ) -> Result<Self, ForgeError> {
        Ok(Self {
            http: ForgeHttp::new_with_client(
                base,
                config,
                credential,
                TokenHeader::PrivateToken,
                custom_ca,
            )?,
            receipts_limit: config.receipts_limit,
        })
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

    /// The URL-encoded project path (`owner%2Frepo`) GitLab's project
    /// endpoints take instead of numeric ids (M78 T1: remotes carry
    /// `owner/repo`, so the encoded path spares the lookup round trip).
    #[must_use]
    pub fn project_path(repo: &ForgeRepoRef) -> String {
        format!(
            "{}%2F{}",
            percent_encode(&repo.owner),
            percent_encode(&repo.repo)
        )
    }

    /// The pipelines page for one branch (T1, bounded page).
    async fn pipelines(&self, repo: &ForgeRepoRef, branch: &str) -> Result<Value, ForgeError> {
        self.http
            .get(&format!(
                "/projects/{}/pipelines?ref={branch}&per_page={PAGE_SIZE}",
                Self::project_path(repo)
            ))
            .await
    }

    /// The jobs of one pipeline (M78 T1 / M81 T1): names, URLs and the
    /// failed flag; the URLs deep-link to each job — log bodies are never
    /// fetched, M81 T1 keeps that user-initiated. The page is bounded at
    /// 100 (INV-13) so a full stage list answers in one round trip.
    async fn failed_jobs(&self, repo: &ForgeRepoRef, pipeline_id: u64) -> Vec<FailingCheck> {
        let body = self
            .http
            .get(&format!(
                "/projects/{}/pipelines/{pipeline_id}/jobs?per_page={JOBS_PAGE_SIZE}",
                Self::project_path(repo)
            ))
            .await
            .unwrap_or(Value::Null);
        Self::map_jobs(&body)
            .into_iter()
            .filter(|job| job.failed)
            .map(|job| FailingCheck {
                name: job.name,
                html_url: job.html_url,
            })
            .collect()
    }
}

/// Percent-encodes one project-path segment (owner or repo slugs are
/// typically URL-safe; the encoding is total so nested-group paths and
/// dots never corrupt the URL). Shared with the M79 providers — Bitbucket
/// and Gitea paths carry the same slug vocabulary.
pub(crate) fn percent_encode(segment: &str) -> String {
    let mut encoded = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            let _ = std::fmt::Write::write_fmt(&mut encoded, format_args!("%{byte:02X}"));
        }
    }
    encoded
}

/// The pure GitLab token chain (M78 T1, the M73 T4 shape): the vault
/// resolution happens in [`resolve_gitlab_chain`]; the environment
/// candidates are `GITLAB_TOKEN` first, `GITLAB_ACCESS_TOKEN` second.
#[must_use]
pub fn pick_gitlab_token(
    gitlab_token: Option<&str>,
    gitlab_access_token: Option<&str>,
) -> Option<String> {
    let token = gitlab_token
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .or_else(|| gitlab_access_token.map(str::trim).filter(|t| !t.is_empty()))?;
    Some(token.to_string())
}

/// The live GitLab token chain: vault account first (when a vault is
/// supplied), then the documented environment variables.
#[must_use]
pub fn resolve_gitlab_chain(vault: Option<&ForgeVault>) -> Option<ResolvedCredential> {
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
    let primary = std::env::var("GITLAB_TOKEN").ok();
    let secondary = std::env::var("GITLAB_ACCESS_TOKEN").ok();
    pick_gitlab_token(primary.as_deref(), secondary.as_deref()).map(|token| ResolvedCredential {
        token,
        source: crate::vault::CredentialSource::EnvVar("GITLAB_TOKEN"),
    })
}

#[async_trait::async_trait]
impl Forge for GitlabForge {
    /// M79 T1: GitLab implements the full vocabulary (M78 normalized the
    /// MR/pipeline surfaces onto it).
    fn capabilities(&self) -> crate::forge_capabilities::ForgeCapabilities {
        crate::forge_capabilities::gitlab_capabilities()
    }

    async fn repo_info(&self, repo: &ForgeRepoRef) -> Result<ForgeRepoInfo, ForgeError> {
        let body = self
            .http
            .get(&format!("/projects/{}", Self::project_path(repo)))
            .await?;
        let default_branch = body
            .get("default_branch")
            .and_then(Value::as_str)
            .ok_or_else(|| ForgeError::Protocol("missing default_branch".into()))?
            .to_string();
        let html_url = body
            .get("web_url")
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
        // A2: the branch rides the path; the commit-status endpoint is the
        // rollup vocabulary the dashboard renders.
        let body = self
            .http
            .get(&format!(
                "/projects/{}/repository/commits/{branch}/status",
                Self::project_path(repo)
            ))
            .await?;
        let state = body
            .get("status")
            .and_then(Value::as_str)
            .map_or_else(String::new, Self::map_commit_status_state);
        Ok(ChecksSummary { state })
    }

    /// The typed branch-level CI (M75 shapes over M78 T1): the latest
    /// pipeline for the ref answers the state; a failed pipeline collects
    /// its failed job names (A2 parity). A ref with no pipelines reports
    /// [`CiState::Unknown`] — never a silent guess (INV-15).
    async fn branch_ci(&self, repo: &ForgeRepoRef, branch: &str) -> Result<BranchCi, ForgeError> {
        let pipelines = self.pipelines(repo, branch).await?;
        let Some(latest) = pipelines.as_array().and_then(|rows| rows.first()) else {
            return Ok(BranchCi {
                branch: branch.to_string(),
                state: CiState::Unknown,
                head_sha: String::new(),
                failing_checks: Vec::new(),
            });
        };
        let status = latest
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let head_sha = latest
            .get("sha")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let state = match status {
            "running" | "pending" | "preparing" => CiState::Pending,
            other => CiState::parse(&Self::map_pipeline_status_to_conclusion(other)),
        };
        let failing_checks = if state == CiState::Failure {
            let pipeline_id = latest
                .get("id")
                .and_then(Value::as_i64)
                .and_then(|id| u64::try_from(id).ok())
                .unwrap_or_default();
            self.failed_jobs(repo, pipeline_id).await
        } else {
            Vec::new()
        };
        Ok(BranchCi {
            branch: branch.to_string(),
            state,
            head_sha,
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
                "/projects/{}/merge_requests?state=merged&target_branch={branch}&order_by=updated_at&sort=desc&per_page={}",
                Self::project_path(repo),
                self.receipts_limit
            ))
            .await?;
        Ok(Self::map_merged_mrs(&body, self.receipts_limit))
    }

    /// The branch→MR query (T1) with the approvals and discussions
    /// sub-reads for the review decision and the unresolved-thread count;
    /// a failed sub-read leaves the field honestly absent (INV-15).
    async fn pull_request_for_branch(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<Option<ForgePullRequest>, ForgeError> {
        let body = self
            .http
            .get(&format!(
                "/projects/{}/merge_requests?source_branch={branch}&state=all&order_by=updated_at&sort=desc&per_page={PAGE_SIZE}",
                Self::project_path(repo)
            ))
            .await?;
        let Some(row) = body
            .as_array()
            .and_then(|rows| rows.first())
            .and_then(Self::map_mr_row_to_pull_request)
        else {
            return Ok(None);
        };
        let number = row.number;
        let approvals = self
            .http
            .get(&format!(
                "/projects/{}/merge_requests/{number}/approvals",
                Self::project_path(repo)
            ))
            .await;
        let review_decision = approvals
            .ok()
            .and_then(|body| Self::map_approvals_decision(&body));
        let discussions = self
            .http
            .get(&format!(
                "/projects/{}/merge_requests/{number}/discussions?per_page={PAGE_SIZE}",
                Self::project_path(repo)
            ))
            .await;
        let unresolved_comment_threads = discussions
            .ok()
            .and_then(|body| Self::map_discussions_unresolved(&body));
        Ok(Some(ForgePullRequest {
            review_decision,
            unresolved_comment_threads,
            ..row
        }))
    }

    /// Pipelines are GitLab's workflow runs (T2: pipeline ↔ check suite).
    async fn workflow_runs(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<Vec<ForgeWorkflowRun>, ForgeError> {
        let body = self.pipelines(repo, branch).await?;
        Ok(Self::map_pipelines_to_runs(&body))
    }

    /// The jobs of one pipeline (M81 T1): names, URLs and the failed flag.
    async fn workflow_run_jobs(
        &self,
        repo: &ForgeRepoRef,
        run_id: u64,
    ) -> Result<Vec<crate::forge_runs::ForgeRunJob>, ForgeError> {
        let body = self
            .http
            .get(&format!(
                "/projects/{}/pipelines/{run_id}/jobs?per_page={JOBS_PAGE_SIZE}",
                Self::project_path(repo)
            ))
            .await?;
        Ok(Self::map_jobs(&body))
    }

    async fn issues(&self, repo: &ForgeRepoRef) -> Result<Vec<ForgeIssue>, ForgeError> {
        let body = self
            .http
            .get(&format!(
                "/projects/{}/issues?state=opened&per_page={PAGE_SIZE}",
                Self::project_path(repo)
            ))
            .await?;
        Ok(body.as_array().map_or_else(Vec::new, |issues| {
            issues
                .iter()
                .take(usize::try_from(PAGE_SIZE).unwrap_or(10))
                .filter_map(|issue| {
                    Some(ForgeIssue {
                        number: u64::try_from(issue.get("iid")?.as_i64()?).ok()?,
                        title: issue.get("title")?.as_str()?.to_string(),
                        html_url: issue.get("web_url")?.as_str()?.to_string(),
                        // The endpoint filters `state=opened` (M80: the
                        // list vocabulary carries the field when present).
                        state: issue
                            .get("state")
                            .and_then(Value::as_str)
                            .and_then(ForgeIssueState::parse)
                            .unwrap_or(ForgeIssueState::Open),
                    })
                })
                .collect()
        }))
    }

    /// One issue by iid, read-only (M80 T2): title plus the open/closed
    /// state the cockpit renders (A1).
    async fn issue(&self, repo: &ForgeRepoRef, number: u64) -> Result<ForgeIssue, ForgeError> {
        let body = self
            .http
            .get(&format!(
                "/projects/{}/issues/{number}",
                Self::project_path(repo)
            ))
            .await?;
        let title = body
            .get("title")
            .and_then(Value::as_str)
            .ok_or_else(|| ForgeError::Protocol("issue response missing title".to_string()))?;
        let state_raw = body
            .get("state")
            .and_then(Value::as_str)
            .ok_or_else(|| ForgeError::Protocol("issue response missing state".to_string()))?;
        let state = ForgeIssueState::parse(state_raw)
            .ok_or_else(|| ForgeError::Protocol(format!("unknown issue state '{state_raw}'")))?;
        Ok(ForgeIssue {
            number,
            title: title.to_string(),
            html_url: body
                .get("web_url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            state,
        })
    }
}

pub mod actions;
pub mod maps;

/// The M143 PR create seam is not implemented for this provider yet —
/// the default [`crate::forge_write::ForgePrCreate`] body answers
/// `Unsupported` (M79 T3: the capability is a declaration, never a
/// guess, INV-15).
impl crate::forge_write::ForgePrCreate for GitlabForge {}
