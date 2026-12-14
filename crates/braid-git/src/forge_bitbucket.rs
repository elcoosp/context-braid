//! The async Bitbucket Cloud provider (M79 T1, `docs/milestones/M79.md`):
//! `bitbucket.org` workspaces behind the M73 [`Forge`] seam, riding the
//! shared [`crate::forge_http`] transport. The pure fixture mappings live
//! next to the provider so the conformance battery and the
//! `forge_providers_criterion` bench pin them.
//!
//! Plan contract (quoted for plan-fidelity) — **T1** "Implement providers
//! behind the same trait with feature flags and capability reporting (not
//! every provider supports every feature)": Bitbucket Cloud's REST 2.0
//! exposes no PR-mutation verbs (the draft toggle and review requests are
//! web-only), no failed-jobs-only re-run, and pipeline steps answer by
//! pipeline uuid while the run id carries the per-repo build number — so
//! [`crate::forge_capabilities::bitbucket_capabilities`] declares the read
//! surfaces only, and an undeclared verb degrades to
//! [`ForgeError::Unsupported`] instead of being guessed (INV-15).
//!
//! Auth (T1 token chain): a repository/API access token rides
//! `Authorization: Bearer`, resolved from the vault (M74) when supplied
//! and `BITBUCKET_TOKEN` otherwise.

use crate::forge::{
    BranchCi, ChecksSummary, CiState, FailingCheck, Forge, ForgeError, ForgeIssue, ForgeIssueState,
    ForgePullRequest, ForgeRepoInfo, ForgeRepoRef, ForgeWorkflowRun,
};
use crate::forge_capabilities::bitbucket_capabilities;
use crate::forge_github::ForgeConfig;
use crate::forge_http::{ForgeHttp, TokenHeader, parse_rfc3339_utc_ms};
use crate::vault::{ForgeVault, ResolvedCredential};
use serde_json::Value;

/// Page size for list endpoints (bounded payloads, INV-13) — the M73
/// convention.
pub(crate) const PAGE_SIZE: u32 = 10;

/// The Bitbucket Cloud REST 2.0 provider (M79 T1). One instance per
/// workspace; cheap to share behind an `Arc`.
pub struct BitbucketForge {
    http: ForgeHttp,
    /// M77 T2 convention: how many merged receipts one refresh carries.
    receipts_limit: usize,
}

impl BitbucketForge {
    /// A provider for `base` (the API root prefix, e.g.
    /// `https://api.bitbucket.org/2.0` or a mock's `http://127.0.0.1:port`)
    /// with the default config and the `BITBUCKET_TOKEN` chain.
    #[must_use]
    pub fn new(base: &str) -> Self {
        Self::with_config(base, &ForgeConfig::default())
    }

    /// A provider with explicit knobs (tests, per-host vault accounts).
    #[must_use]
    pub fn with_config(base: &str, config: &ForgeConfig) -> Self {
        Self::with_token(base, config, resolve_bitbucket_chain(None))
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

    /// Parses a Bitbucket remote (`https://user@bitbucket.org/ws/repo.git`)
    /// through the generic [`crate::forge::parse_remote`] — Bitbucket Cloud
    /// slugs are the usual two segments, so the shared parser answers.
    #[must_use]
    pub fn parse_remote(raw: &str) -> Option<ForgeRepoRef> {
        crate::forge::parse_remote(raw).filter(|parsed| {
            parsed
                .host
                .split('.')
                .any(|label| label.eq_ignore_ascii_case("bitbucket"))
        })
    }

    /// The URL-encoded workspace/repo path (the shared M78 encoder).
    #[must_use]
    pub fn repo_path(repo: &ForgeRepoRef) -> String {
        format!(
            "{}/{}",
            crate::forge_gitlab::percent_encode(&repo.owner),
            crate::forge_gitlab::percent_encode(&repo.repo)
        )
    }

    /// Resolves the branch's head commit hash (`refs/branches/{branch}`),
    /// the commit Bitbucket's per-commit status pages key on.
    async fn branch_head_sha(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<String, ForgeError> {
        let body = self
            .http
            .get(&format!(
                "/repositories/{}/refs/branches/{branch}",
                Self::repo_path(repo)
            ))
            .await?;
        body.get("target")
            .and_then(|target| target.get("hash"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| ForgeError::Protocol("missing target.hash".into()))
    }

    /// The commit-status page for one commit (the only CI surface the
    /// REST 2.0 API exposes).
    async fn commit_statuses(&self, repo: &ForgeRepoRef, sha: &str) -> Result<Value, ForgeError> {
        self.http
            .get(&format!(
                "/repositories/{}/commit/{sha}/statuses",
                Self::repo_path(repo)
            ))
            .await
    }

    /// Maps a recorded `/pipelines` page onto normalized
    /// [`ForgeWorkflowRun`] rows (build number as the run id, the target
    /// ref as the display name — a pipeline row carries no workflow name).
    #[must_use]
    pub fn map_pipelines_to_runs(body: &Value) -> Vec<ForgeWorkflowRun> {
        body.as_array().map_or_else(Vec::new, |rows| {
            rows.iter()
                .take(usize::try_from(PAGE_SIZE).unwrap_or(10))
                .filter_map(|row| {
                    let state = row.get("state")?;
                    let name = state.get("name")?.as_str()?.to_string();
                    let result = state
                        .get("result")
                        .and_then(|r| r.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    Some(ForgeWorkflowRun {
                        id: u64::try_from(row.get("build_number")?.as_i64()?).ok()?,
                        name: row
                            .get("target")
                            .and_then(|t| t.get("ref_name"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        status: Self::map_pipeline_state_to_run_status(&name, &result),
                        conclusion: Self::map_pipeline_state_to_conclusion(&name, &result),
                        html_url: row
                            .get("links")
                            .and_then(|l| l.get("html"))
                            .and_then(|h| h.get("href"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    })
                })
                .collect()
        })
    }

    /// The Bitbucket pipeline state onto the GitHub run `status`
    /// vocabulary (T2: pipeline ↔ check suite).
    #[must_use]
    pub fn map_pipeline_state_to_run_status(state: &str, result: &str) -> String {
        match state {
            "COMPLETED" => "completed".to_string(),
            "IN_PROGRESS" => "in_progress".to_string(),
            "PENDING_BUILD" | "QUEUED" => "queued".to_string(),
            _ => Self::result_or_empty(result),
        }
    }

    /// The Bitbucket pipeline state onto the GitHub `conclusion`
    /// vocabulary (`""` while the run is active).
    #[must_use]
    pub fn map_pipeline_state_to_conclusion(state: &str, result: &str) -> String {
        match state {
            "COMPLETED" => match result {
                "SUCCESSFUL" => "success".to_string(),
                "FAILED" | "STOPPED" => "failure".to_string(),
                _ => String::new(),
            },
            _ => String::new(),
        }
    }

    /// Terminal pipelines map their result; anything else answers honestly
    /// empty.
    fn result_or_empty(result: &str) -> String {
        if result.is_empty() {
            String::new()
        } else {
            "completed".to_string()
        }
    }

    /// Maps a recorded merged-`/pullrequests` page onto the dashboard
    /// receipt shape (M77 T2 fields). Bitbucket timestamps answer as
    /// `+00:00` offsets — normalized before the shared M77 parser.
    #[must_use]
    pub fn map_merged_prs(body: &Value, receipts_limit: usize) -> Vec<braid_model::MergedPr> {
        body.as_array().map_or_else(Vec::new, |rows| {
            rows.iter()
                .take(receipts_limit)
                .filter_map(|row| {
                    Some(braid_model::MergedPr {
                        number: u64::try_from(row.get("id")?.as_i64()?).ok()?,
                        title: row.get("title")?.as_str()?.to_string(),
                        url: row
                            .get("links")
                            .and_then(|l| l.get("html"))
                            .and_then(|h| h.get("href"))
                            .and_then(Value::as_str)?
                            .to_string(),
                        merged_at_ms: row
                            .get("merged_at")
                            .and_then(Value::as_str)
                            .and_then(Self::parse_bitbucket_time)
                            .unwrap_or_default(),
                        author: row
                            .get("author")
                            .and_then(|a| a.get("display_name"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        base_branch: row
                            .get("destination")
                            .and_then(|d| d.get("branch"))
                            .and_then(|b| b.get("name"))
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

    /// Normalizes a Bitbucket ISO 8601 timestamp (`2026-12-01T00:00:00
    /// +00:00`) onto the shared M77 parser's `Z`-suffixed form; `None` for
    /// anything else (honest absence).
    #[must_use]
    pub fn parse_bitbucket_time(raw: &str) -> Option<i64> {
        let normalized = raw
            .trim()
            .strip_suffix("+00:00")
            .map_or_else(String::new, |rest| format!("{rest}Z"));
        parse_rfc3339_utc_ms(&normalized)
    }

    /// Maps the recorded branch-PR page onto the typed PR snapshot: the
    /// review decision comes from the `approved` participants (Bitbucket
    /// has no changes-requested vote — a reviewer without approval stays
    /// honestly `ReviewRequired`, INV-15), mergeability stays `Unknown`
    /// (not exposed by the API) and threads stay `None`.
    #[must_use]
    pub fn map_pull_request(row: &Value) -> Option<ForgePullRequest> {
        let participants = row.get("participants").and_then(Value::as_array);
        let approved = participants.is_some_and(|rows| {
            rows.iter()
                .any(|p| p.get("approved").and_then(Value::as_bool) == Some(true))
        });
        Some(ForgePullRequest {
            number: u64::try_from(row.get("id")?.as_i64()?).ok()?,
            title: row.get("title")?.as_str()?.to_string(),
            html_url: row
                .get("links")
                .and_then(|l| l.get("html"))
                .and_then(|h| h.get("href"))
                .and_then(Value::as_str)?
                .to_string(),
            state: match row.get("state").and_then(Value::as_str) {
                Some("OPEN") if row.get("draft").and_then(Value::as_bool) == Some(true) => {
                    crate::forge::PrState::Draft
                }
                Some("MERGED") => crate::forge::PrState::Merged,
                Some("DECLINED" | "SUPERSEDED") => crate::forge::PrState::Closed,
                _ => crate::forge::PrState::Open,
            },
            review_decision: if approved {
                Some(crate::forge::PrReviewDecision::Approved)
            } else {
                Some(crate::forge::PrReviewDecision::ReviewRequired)
            },
            requested_reviewers: row.get("reviewers").and_then(Value::as_array).map_or_else(
                Vec::new,
                |rows| {
                    rows.iter()
                        .filter_map(|r| {
                            r.get("display_name")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        })
                        .collect()
                },
            ),
            unresolved_comment_threads: None,
            merge_state: crate::forge::PrMergeState::Unknown,
            labels: Vec::new(),
            head_branch: row
                .get("source")
                .and_then(|s| s.get("branch"))
                .and_then(|b| b.get("name"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        })
    }

    /// Maps the recorded commit-status page onto the failing checks (the
    /// `FAILED` states; the display name falls back to the status key).
    #[must_use]
    pub fn map_failing_statuses(body: &Value) -> Vec<FailingCheck> {
        body.as_array().map_or_else(Vec::new, |rows| {
            rows.iter()
                .filter(|row| row.get("state").and_then(Value::as_str) == Some("FAILED"))
                .filter_map(|row| {
                    Some(FailingCheck {
                        name: row
                            .get("name")
                            .and_then(Value::as_str)
                            .or_else(|| row.get("key").and_then(Value::as_str))?
                            .to_string(),
                        html_url: row
                            .get("url")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    })
                })
                .collect()
        })
    }

    /// The commit-status rollup vocabulary (M73 `ChecksSummary`): a failed
    /// status decides, an in-progress one keeps the branch pending,
    /// otherwise the page answers success — an empty page stays empty
    /// (honest "no checks", INV-15).
    #[must_use]
    pub fn rollup_statuses(body: &Value) -> String {
        let states: Vec<&str> = body.as_array().map_or_else(Vec::new, |rows| {
            rows.iter()
                .filter_map(|row| row.get("state").and_then(Value::as_str))
                .collect()
        });
        if states.is_empty() {
            return String::new();
        }
        if states.contains(&"FAILED") {
            return "failure".to_string();
        }
        if states.contains(&"INPROGRESS") {
            return "pending".to_string();
        }
        "success".to_string()
    }

    /// Maps the recorded issues page onto the typed issue list.
    #[must_use]
    pub fn map_issues(body: &Value) -> Vec<ForgeIssue> {
        body.as_array().map_or_else(Vec::new, |rows| {
            rows.iter()
                .take(usize::try_from(PAGE_SIZE).unwrap_or(10))
                .filter_map(|row| {
                    Some(ForgeIssue {
                        number: u64::try_from(row.get("id")?.as_i64()?).ok()?,
                        title: row.get("title")?.as_str()?.to_string(),
                        html_url: row
                            .get("links")
                            .and_then(|l| l.get("html"))
                            .and_then(|h| h.get("href"))
                            .and_then(Value::as_str)?
                            .to_string(),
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

/// The pure Bitbucket token chain (the M73 T4 shape): the vault
/// resolution happens in [`resolve_bitbucket_chain`]; the environment
/// candidate is `BITBUCKET_TOKEN`.
#[must_use]
pub fn pick_bitbucket_token(bitbucket_token: Option<&str>) -> Option<String> {
    bitbucket_token
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// The live Bitbucket token chain: vault account first (when a vault is
/// supplied), then `BITBUCKET_TOKEN`.
#[must_use]
pub fn resolve_bitbucket_chain(vault: Option<&ForgeVault>) -> Option<ResolvedCredential> {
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
    let token = std::env::var("BITBUCKET_TOKEN").ok();
    pick_bitbucket_token(token.as_deref()).map(|token| ResolvedCredential {
        token,
        source: crate::vault::CredentialSource::EnvVar("BITBUCKET_TOKEN"),
    })
}

#[async_trait::async_trait]
impl Forge for BitbucketForge {
    fn capabilities(&self) -> crate::forge_capabilities::ForgeCapabilities {
        bitbucket_capabilities()
    }

    async fn repo_info(&self, repo: &ForgeRepoRef) -> Result<ForgeRepoInfo, ForgeError> {
        let body = self
            .http
            .get(&format!("/repositories/{}", Self::repo_path(repo)))
            .await?;
        let default_branch = body
            .get("mainbranch")
            .and_then(|b| b.get("name"))
            .and_then(Value::as_str)
            .ok_or_else(|| ForgeError::Protocol("missing mainbranch.name".into()))?
            .to_string();
        let html_url = body
            .get("links")
            .and_then(|l| l.get("html"))
            .and_then(|h| h.get("href"))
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
        let sha = self.branch_head_sha(repo, branch).await?;
        let body = self.commit_statuses(repo, &sha).await?;
        let state = body.get("values").map_or_default(Self::rollup_statuses);
        Ok(ChecksSummary { state })
    }

    /// The typed branch CI over the per-commit status page: a failed page
    /// collects its failing check names; a ref with no statuses reports
    /// [`CiState::Unknown`] — never a silent guess (INV-15). The head sha
    /// renders abbreviated (the dashboard's seven-char form).
    async fn branch_ci(&self, repo: &ForgeRepoRef, branch: &str) -> Result<BranchCi, ForgeError> {
        let sha = self.branch_head_sha(repo, branch).await?;
        let body = self.commit_statuses(repo, &sha).await?;
        let states: Vec<&str> =
            body.get("values")
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |rows| {
                    rows.iter()
                        .filter_map(|row| row.get("state").and_then(Value::as_str))
                        .collect()
                });
        if states.is_empty() {
            return Ok(BranchCi {
                branch: branch.to_string(),
                state: CiState::Unknown,
                head_sha: sha.get(0..7).unwrap_or_default().to_string(),
                failing_checks: Vec::new(),
            });
        }
        let state = if states.contains(&"FAILED") {
            CiState::Failure
        } else if states.contains(&"INPROGRESS") {
            CiState::Pending
        } else {
            CiState::Success
        };
        let failing_checks = if state == CiState::Failure {
            body.get("values")
                .map_or_default(Self::map_failing_statuses)
        } else {
            Vec::new()
        };
        Ok(BranchCi {
            branch: branch.to_string(),
            state,
            head_sha: sha.get(0..7).unwrap_or_default().to_string(),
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
                "/repositories/{}/pullrequests?state=MERGED&target.branch.name={branch}&sort=-updated_on&pagelen={}",
                Self::repo_path(repo),
                self.receipts_limit
            ))
            .await?;
        Ok(body
            .get("values")
            .map_or_default(|values| Self::map_merged_prs(values, self.receipts_limit)))
    }

    /// The branch→PR query with the review decision from the approved
    /// participants; a branch with no PR answers honestly `None`.
    async fn pull_request_for_branch(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<Option<ForgePullRequest>, ForgeError> {
        let body = self
            .http
            .get(&format!(
                "/repositories/{}/pullrequests?state=OPEN&source.branch.name={branch}&sort=-updated_on&pagelen={PAGE_SIZE}",
                Self::repo_path(repo)
            ))
            .await?;
        let row = body
            .get("values")
            .and_then(Value::as_array)
            .and_then(|rows| rows.first())
            .and_then(Self::map_pull_request);
        Ok(row)
    }

    /// Pipelines are Bitbucket's workflow runs (T2: pipeline ↔ check
    /// suite).
    async fn workflow_runs(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<Vec<ForgeWorkflowRun>, ForgeError> {
        let body = self
            .http
            .get(&format!(
                "/repositories/{}/pipelines?target.ref_name={branch}&sort=-created_on&pagelen={PAGE_SIZE}",
                Self::repo_path(repo)
            ))
            .await?;
        Ok(body
            .get("values")
            .map_or_default(Self::map_pipelines_to_runs))
    }

    async fn issues(&self, repo: &ForgeRepoRef) -> Result<Vec<ForgeIssue>, ForgeError> {
        let body = self
            .http
            .get(&format!(
                "/repositories/{}/issues?sort=-created_on&pagelen={PAGE_SIZE}",
                Self::repo_path(repo)
            ))
            .await?;
        Ok(body.get("values").map_or_default(Self::map_issues))
    }
}

/// The M143 PR create seam is not implemented for this provider yet —
/// the default [`crate::forge_write::ForgePrCreate`] body answers
/// `Unsupported` (M79 T3: the capability is a declaration, never a
/// guess, INV-15).
impl crate::forge_write::ForgePrCreate for BitbucketForge {}
