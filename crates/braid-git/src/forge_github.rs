//! The async GitHub provider (M73, `docs/milestones/M73.md` T2): reqwest
//! with rustls, conditional requests (ETag/If-None-Match), rate-limit
//! handling, per-host concurrency limits, request budgeting and timeouts.
//!
//! Guardrails pinned by the plan:
//! - **A1** — zero process spawning (the `gh` subprocess is gone); every
//!   call honours a timeout.
//! - **A2** — the branch is always a parameter (the old `gh` query was
//!   hard-wired to `main`).
//! - **A3** — 304 responses cost no budget; a per-hour budget caps the
//!   request flood (< 20 requests/hour per active repo in the daemon's
//!   cadence).

mod pr;

mod runs;

use crate::forge::{
    BranchCi, ChecksSummary, CiState, FailingCheck, Forge, ForgeError, ForgeIssue, ForgeIssueState,
    ForgePullRequest, ForgeRepoInfo, ForgeRepoRef, ForgeWorkflowRun,
};
use crate::forge_runs::ForgeRunJob;

pub use crate::forge_http::parse_rfc3339_utc_ms;
use anyhow::Result;
use reqwest::{Client, StatusCode};
use serde_json::Value;
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

/// Provider defaults (M73 A3 cadence: the daemon refreshes per repo at
/// most every two minutes, so a few hundred requests/hour is far above the
/// observed < 20/active-repo budget; the cap exists to fail loudly).
const DEFAULT_BUDGET_PER_HOUR: u32 = 300;
/// Default per-host concurrent requests (M73 T2).
const DEFAULT_MAX_CONCURRENCY: usize = 4;
/// Default connect deadline (M73 A1).
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Default whole-request deadline (M73 A1).
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// One secondary-rate-limit retry after this backoff (M73 T2).
const DEFAULT_BACKOFF: Duration = Duration::from_secs(2);
/// Page size for list endpoints (bounded payloads, INV-13).
const PAGE_SIZE: u32 = 10;
/// M77 T2: the default receipt count (the M77 plan replaces the M0-era
/// cap of three).
const DEFAULT_RECEIPTS_LIMIT: usize = 10;

/// Tunable knobs (tests shrink the deadlines and the budget).
#[derive(Debug, Clone)]
pub struct ForgeConfig {
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
    pub budget_per_hour: u32,
    pub max_concurrency: usize,
    pub backoff: Duration,
    /// M77 T2: how many merged receipts one refresh carries ("configurable
    /// count" — the old rollup was hard-wired to three).
    pub receipts_limit: usize,
}

impl Default for ForgeConfig {
    fn default() -> Self {
        Self {
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            budget_per_hour: DEFAULT_BUDGET_PER_HOUR,
            max_concurrency: DEFAULT_MAX_CONCURRENCY,
            backoff: DEFAULT_BACKOFF,
            receipts_limit: DEFAULT_RECEIPTS_LIMIT,
        }
    }
}

#[derive(Clone)]
struct CacheEntry {
    etag: String,
    body: Value,
}

/// The GitHub REST provider (M73 T2). One instance per API host; cheap to
/// clone-free share behind an `Arc`.
pub struct GithubForge {
    http: Client,
    base: String,
    token: Option<String>,
    /// Where the resolved credential came from (M74 T2 chain evidence for
    /// `braid auth status` and the doctor).
    credential_source: Option<crate::vault::CredentialSource>,
    etags: Mutex<HashMap<String, CacheEntry>>,
    budget_used: AtomicU32,
    budget_window: Mutex<Vec<Instant>>,
    budget_per_hour: u32,
    budget_window_len: Duration,
    backoff: Duration,
    /// M77 T2: the receipts count this provider serves.
    receipts_limit: usize,
    permits: Arc<Semaphore>,
}

impl GithubForge {
    /// A provider for `base` (an API root prefix, e.g. `https://api.github.com`
    /// or a mock's `http://127.0.0.1:port`) with the default config and the
    /// T4 credential resolution.
    #[must_use]
    pub fn new(base: &str) -> Self {
        Self::with_config(base, &ForgeConfig::default())
    }

    /// A provider with explicit knobs (tests, GHES deployments). The
    /// credential comes from the M73 chain (env, then gh's hosts.yml).
    #[must_use]
    pub fn with_config(base: &str, config: &ForgeConfig) -> Self {
        Self::with_credentials(
            base,
            config,
            crate::forge::resolve_github_token().map(|token| crate::vault::ResolvedCredential {
                token,
                source: crate::vault::CredentialSource::GhHosts,
            }),
        )
    }

    /// M74 T2/T4 wire-up: a provider whose credential resolves through the
    /// vault chain first (vault → env → gh hosts.yml) and falls back to the
    /// bare M73 chain when no vault is supplied.
    #[must_use]
    pub fn with_vault(
        base: &str,
        config: &ForgeConfig,
        vault: Option<&crate::vault::ForgeVault>,
    ) -> Self {
        Self::with_credentials(base, config, crate::vault::resolve_credential_chain(vault))
    }

    fn with_credentials(
        base: &str,
        config: &ForgeConfig,
        token: Option<crate::vault::ResolvedCredential>,
    ) -> Self {
        let http = Client::builder()
            .connect_timeout(config.connect_timeout)
            .timeout(config.request_timeout)
            .user_agent(concat!("context-braid/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();
        let permits = Arc::new(Semaphore::new(config.max_concurrency));
        let (token, credential_source) = token.map_or((None, None), |resolved| {
            (Some(resolved.token.clone()), Some(resolved.source))
        });
        Self {
            http,
            base: base.trim_end_matches('/').to_string(),
            token,
            credential_source,
            etags: Mutex::new(HashMap::new()),
            budget_used: AtomicU32::new(0),
            budget_window: Mutex::new(Vec::new()),
            budget_per_hour: config.budget_per_hour,
            budget_window_len: Duration::from_secs(3600),
            backoff: config.backoff,
            receipts_limit: config.receipts_limit,
            permits,
        }
    }

    /// Requests consumed within the current budget window (A3 evidence).
    #[must_use]
    pub fn budget_used(&self) -> u32 {
        self.budget_used.load(Ordering::Relaxed)
    }

    /// The credential this provider resolves (M74 T4 `braid auth status`
    /// evidence): token plus its chain source, or `None`.
    #[must_use]
    pub fn resolved_credential(&self) -> Option<crate::vault::ResolvedCredential> {
        self.token
            .as_ref()
            .map(|token| crate::vault::ResolvedCredential {
                token: token.clone(),
                source: self
                    .credential_source
                    .unwrap_or(crate::vault::CredentialSource::GhHosts),
            })
    }

    /// Pre-send gate (M73 A3): a full window refuses before another
    /// request leaves, without recording consumption.
    fn check_budget(&self) -> Result<(), ForgeError> {
        let window = self
            .budget_window
            .lock()
            .map_err(|_| ForgeError::Protocol("budget lock poisoned".into()))?;
        let now = Instant::now();
        let live = window
            .iter()
            .filter(|at| now.duration_since(**at) < self.budget_window_len)
            .count();
        if live >= usize::try_from(self.budget_per_hour).unwrap_or(usize::MAX) {
            return Err(ForgeError::RateLimit {
                retry_after_secs: None,
            });
        }
        Ok(())
    }

    /// Records one consumed request (M73 A3: a 304 never records).
    fn record_usage(&self) {
        if let Ok(mut window) = self.budget_window.lock() {
            window.push(Instant::now());
        }
        self.budget_used.fetch_add(1, Ordering::Relaxed);
    }

    fn cached(&self, url: &str) -> Option<CacheEntry> {
        self.etags.lock().ok()?.get(url).cloned()
    }

    fn store_cache(&self, url: &str, etag: String, body: Value) {
        if let Ok(mut cache) = self.etags.lock() {
            if cache.len() > 256 {
                cache.clear(); // INV-13: bounded cache, full reset is safe
            }
            cache.insert(url.to_string(), CacheEntry { etag, body });
        }
    }

    /// One conditional GET: budget gate → concurrency permit → timeout →
    /// status mapping (M73 T2). A 304 serves the cached body without
    /// consuming budget (A3); a secondary rate limit (403) backs off once
    /// before surfacing.
    async fn get(&self, path: &str) -> Result<Value, ForgeError> {
        let url = format!("{}{}", self.base, path);
        self.check_budget()?;
        match self.raw_get(&url, true).await {
            Ok(body) => Ok(body),
            Err(ForgeError::RateLimit { retry_after_secs }) if retry_after_secs.is_none() => {
                // M73 T2: the secondary rate limit backs off once and
                // retries; a persisted limit surfaces instead of looping.
                tokio::time::sleep(self.backoff).await;
                self.check_budget()?;
                self.raw_get(&url, false).await
            }
            Err(err) => Err(err),
        }
    }

    /// The single conditional request: the parsed body on 2xx/304 (a 304
    /// always finds its cache — the `If-None-Match` header is only sent
    /// when one exists).
    async fn raw_get(&self, url: &str, allow_304: bool) -> Result<Value, ForgeError> {
        let cached = self.cached(url);
        let permit = self
            .permits
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| ForgeError::Protocol("concurrency semaphore closed".into()))?;
        let mut request = self.http.get(url);
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        if allow_304 && let Some(entry) = &cached {
            request = request.header(reqwest::header::IF_NONE_MATCH, entry.etag.clone());
        }
        let response = request.send().await.map_err(|err| {
            if err.is_timeout() {
                ForgeError::Timeout
            } else {
                ForgeError::Network(err.to_string())
            }
        })?;
        let status = response.status();
        if status == StatusCode::NOT_MODIFIED {
            drop(permit);
            return cached
                .map(|entry| entry.body)
                .ok_or_else(|| ForgeError::Protocol("304 without a cached body".into()));
        }
        self.record_usage();
        let etag = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|value| value.to_str().ok())
            .map_or_else(String::new, str::to_string);
        let outcome = match status {
            StatusCode::OK => {
                let body: Value = response
                    .json()
                    .await
                    .map_err(|err| ForgeError::Protocol(err.to_string()))?;
                if !etag.is_empty() {
                    self.store_cache(url, etag, body.clone());
                }
                Some(body)
            }
            StatusCode::UNAUTHORIZED => return Err(ForgeError::Auth),
            StatusCode::FORBIDDEN => {
                return Err(ForgeError::RateLimit {
                    retry_after_secs: None,
                });
            }
            StatusCode::NOT_FOUND => return Err(ForgeError::NotFound(url.to_string())),
            StatusCode::TOO_MANY_REQUESTS => {
                return Err(ForgeError::RateLimit {
                    retry_after_secs: retry_after(&response),
                });
            }
            _ => return Err(ForgeError::Network(format!("unexpected status {status}"))),
        };
        drop(permit);
        outcome.ok_or_else(|| ForgeError::Protocol("200 without a body".into()))
    }

    /// Pulls mapped onto the dashboard receipt shape (merged only, the
    /// configured count — M77 T2 replaces the M0-era cap of three with the
    /// [`ForgeConfig::receipts_limit`] knob).
    fn map_pull_requests(body: &Value, receipts_limit: usize) -> Vec<braid_model::MergedPr> {
        body.as_array().map_or_else(Vec::new, |prs| {
            prs.iter()
                .filter(|pr| pr.get("merged_at").and_then(Value::as_str).is_some())
                .take(receipts_limit)
                .filter_map(|pr| {
                    Some(braid_model::MergedPr {
                        number: u64::try_from(pr.get("number")?.as_i64()?).ok()?,
                        title: pr.get("title")?.as_str()?.to_string(),
                        url: pr.get("html_url")?.as_str()?.to_string(),
                        // M77 T2: merge time, author and base branch ride
                        // every receipt (absent fields stay honestly empty
                        // — never a fabricated zero-author).
                        merged_at_ms: pr
                            .get("merged_at")
                            .and_then(Value::as_str)
                            .and_then(parse_rfc3339_utc_ms)
                            .unwrap_or(0),
                        author: pr
                            .get("user")
                            .and_then(|user| user.get("login"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        base_branch: pr
                            .get("base")
                            .and_then(|base| base.get("ref"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        is_new: false, // the daemon marks it at assembly (T3)
                    })
                })
                .collect()
        })
    }

    fn map_issues(body: &Value) -> Vec<ForgeIssue> {
        body.as_array().map_or_else(Vec::new, |issues| {
            issues
                .iter()
                .take(usize::try_from(PAGE_SIZE).unwrap_or(10))
                .filter(|issue| issue.get("pull_request").is_none())
                .filter_map(|issue| {
                    Some(ForgeIssue {
                        number: u64::try_from(issue.get("number")?.as_i64()?).ok()?,
                        title: issue.get("title")?.as_str()?.to_string(),
                        html_url: issue.get("html_url")?.as_str()?.to_string(),
                        // The endpoint filters `state=open`; the field is
                        // honored when present, `open` is not a guess then.
                        state: issue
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

/// The `Retry-After` header value in seconds (M73 T2).
fn retry_after(response: &reqwest::Response) -> Option<u64> {
    let raw = response.headers().get(reqwest::header::RETRY_AFTER)?;
    let text = raw.to_str().ok()?;
    u64::from_str(text.trim()).ok()
}

#[async_trait::async_trait]
impl Forge for GithubForge {
    /// M79 T1: GitHub implements the full vocabulary (it defined it).
    fn capabilities(&self) -> crate::forge_capabilities::ForgeCapabilities {
        crate::forge_capabilities::github_capabilities()
    }

    async fn repo_info(&self, repo: &ForgeRepoRef) -> Result<ForgeRepoInfo, ForgeError> {
        let body = self
            .get(&format!("/repos/{}/{}", repo.owner, repo.repo))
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
        // A2: the branch rides the path — the provider never hard-codes
        // `main`; the combined-status endpoint is the rollup the dashboard
        // renders.
        let body = self
            .get(&format!(
                "/repos/{}/{}/commits/{}/status",
                repo.owner, repo.repo, branch
            ))
            .await?;
        let state = body
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        Ok(ChecksSummary { state })
    }

    /// M75 T1/T2 (`docs/milestones/M75.md`): the check-runs endpoint for the
    /// branch's head — the same conditional GET (`ETag`/304) every other
    /// call rides. Any queued/in-progress run keeps the branch pending; a
    /// failed conclusion collects its name and URL (A2); a ref with no
    /// check runs falls back to the legacy combined status before reporting
    /// unknown (INV-15: honest state).
    async fn branch_ci(&self, repo: &ForgeRepoRef, branch: &str) -> Result<BranchCi, ForgeError> {
        let body = self
            .get(&format!(
                "/repos/{}/{}/commits/{branch}/check-runs?per_page={PAGE_SIZE}",
                repo.owner, repo.repo
            ))
            .await?;
        let runs = body
            .get("check_runs")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, Vec::clone);
        let head_sha = body
            .get("head_sha")
            .and_then(Value::as_str)
            .or_else(|| {
                runs.first()
                    .and_then(|run| run.get("head_sha"))
                    .and_then(Value::as_str)
            })
            .unwrap_or_default()
            .to_string();
        if runs.is_empty() {
            // No check runs: the legacy combined status is the honest
            // fallback (repos on statuses-only CI still report).
            let status = self
                .get(&format!(
                    "/repos/{}/{}/commits/{branch}/status",
                    repo.owner, repo.repo
                ))
                .await?;
            let state = status
                .get("state")
                .and_then(Value::as_str)
                .map_or(CiState::Unknown, CiState::parse);
            return Ok(BranchCi {
                branch: branch.to_string(),
                state,
                head_sha: status
                    .get("sha")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                failing_checks: Vec::new(),
            });
        }
        let mut has_pending = false;
        let mut has_success = false;
        let mut failing_checks = Vec::new();
        for run in &runs {
            let status = run
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if status != "completed" {
                // A queued or in-progress run keeps the whole branch pending
                // (M75 A1), whatever the completed runs concluded.
                has_pending = true;
                continue;
            }
            let conclusion = run
                .get("conclusion")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match CiState::parse(conclusion) {
                CiState::Failure => failing_checks.push(FailingCheck {
                    name: run
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    html_url: run
                        .get("html_url")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                }),
                CiState::Success => has_success = true,
                _ => {}
            }
        }
        let state = if has_pending {
            CiState::Pending
        } else if !failing_checks.is_empty() {
            CiState::Failure
        } else if has_success {
            CiState::Success
        } else {
            CiState::Neutral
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
            .get(&format!(
                "/repos/{}/{}/pulls?state=closed&sort=updated&direction=desc&per_page={}&base={branch}",
                repo.owner, repo.repo, self.receipts_limit
            ))
            .await?;
        Ok(Self::map_pull_requests(&body, self.receipts_limit))
    }

    async fn pull_request_for_branch(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<Option<ForgePullRequest>, ForgeError> {
        pr::pull_request_for_branch(self, repo, branch).await
    }

    async fn workflow_runs(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<Vec<ForgeWorkflowRun>, ForgeError> {
        let body = self
            .get(&format!(
                "/repos/{}/{}/actions/runs?branch={branch}&per_page={PAGE_SIZE}",
                repo.owner, repo.repo
            ))
            .await?;
        Ok(runs::map_workflow_runs(&body))
    }

    /// M81 T1 (`docs/milestones/M81.md`): the jobs of one run — names, URLs
    /// and the failed flag; the URL is the log-excerpt deep link (bodies
    /// are never fetched here). The mapping lives in [`runs::map_jobs`].
    async fn workflow_run_jobs(
        &self,
        repo: &ForgeRepoRef,
        run_id: u64,
    ) -> Result<Vec<ForgeRunJob>, ForgeError> {
        let body = self
            .get(&format!(
                "/repos/{}/{}/actions/runs/{run_id}/jobs?per_page=100",
                repo.owner, repo.repo
            ))
            .await?;
        Ok(runs::map_jobs(&body))
    }

    async fn issues(&self, repo: &ForgeRepoRef) -> Result<Vec<ForgeIssue>, ForgeError> {
        let body = self
            .get(&format!(
                "/repos/{}/{}/issues?state=open&per_page={PAGE_SIZE}",
                repo.owner, repo.repo
            ))
            .await?;
        Ok(Self::map_issues(&body))
    }

    /// One issue by number, read-only (M80 T2): title plus the
    /// open/closed state the cockpit renders (A1).
    async fn issue(&self, repo: &ForgeRepoRef, number: u64) -> Result<ForgeIssue, ForgeError> {
        let body = self
            .get(&format!(
                "/repos/{}/{}/issues/{number}",
                repo.owner, repo.repo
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
                .get("html_url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            state,
        })
    }
}

/// The M143 PR create seam for GitHub (`docs/milestones/M143.md`):
/// `POST /repos/{owner}/{repo}/pulls` with the drafted metadata; the
/// labels/assignees ride the issues endpoints when configured (T1
/// defaults). A 401/403 surfaces as [`ForgeError::Auth`] — the
/// actionable re-auth signal (A2).
#[async_trait::async_trait]
impl crate::forge_write::ForgePrCreate for GithubForge {
    async fn create_pull_request(
        &self,
        repo: &ForgeRepoRef,
        draft: &crate::forge_write::ForgePrDraft,
    ) -> Result<ForgePullRequest, ForgeError> {
        let path = format!("/repos/{}/{}/pulls", repo.owner, repo.repo);
        let payload = serde_json::json!({
            "title": draft.title,
            "head": draft.head,
            "base": draft.base,
            "body": draft.body,
            "draft": draft.draft_pr,
        });
        let url = format!("{}{}", self.base, path);
        let mut request = self.http.post(&url).json(&payload);
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        let response = request
            .send()
            .await
            .map_err(|err| ForgeError::Network(err.to_string()))?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(ForgeError::Auth);
        }
        if !status.is_success() {
            let detail = response.text().await.unwrap_or_default();
            return Err(ForgeError::Protocol(format!(
                "create PR returned {status}: {detail}"
            )));
        }
        let value: serde_json::Value = response
            .json()
            .await
            .map_err(|err| ForgeError::Protocol(err.to_string()))?;
        let number = value
            .get("number")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| ForgeError::Protocol("create PR answered without a number".into()))?;
        let html_url = value
            .get("html_url")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        let title = value
            .get("title")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(&draft.title)
            .to_string();
        if !draft.labels.is_empty() || !draft.assignees.is_empty() {
            // Best-effort metadata (T1 defaults): a refusal here must not
            // lose the created PR — the PR is the deliverable.
            let issue_path = format!("/repos/{}/{}/issues/{number}", repo.owner, repo.repo);
            let mut metadata = serde_json::Map::new();
            if !draft.labels.is_empty() {
                metadata.insert("labels".into(), serde_json::json!(draft.labels));
            }
            if !draft.assignees.is_empty() {
                metadata.insert("assignees".into(), serde_json::json!(draft.assignees));
            }
            let meta_url = format!("{}{}", self.base, issue_path);
            let mut meta_request = self
                .http
                .post(&meta_url)
                .json(&serde_json::Value::Object(metadata));
            if let Some(token) = &self.token {
                meta_request = meta_request.bearer_auth(token);
            }
            // best-effort metadata update; the PR itself was already created (M29 T2)
            // best-effort metadata update; the PR itself was already created (M29 T2)
            let _ = meta_request.send().await;
        }
        Ok(ForgePullRequest {
            number,
            title,
            html_url,
            state: crate::forge::PrState::Open,
            review_decision: None,
            requested_reviewers: Vec::new(),
            unresolved_comment_threads: None,
            merge_state: crate::forge::PrMergeState::Unknown,
            labels: draft.labels.clone(),
            head_branch: draft.head.clone(),
        })
    }
}
