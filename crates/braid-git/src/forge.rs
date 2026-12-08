//! The forge abstraction (M73, `docs/milestones/M73.md` T1/T3): one
//! `Forge` trait for PR/CI/issue data and the typed `ForgeError` taxonomy,
//! plus the `gix`-based remote-URL parser that replaces the
//! `remote_to_github_url` string slicing.
//!
//! Plan contract: **T1** "Define `Forge{repo_info, default_branch,
//! branch_checks, pull_requests, workflow_runs, issues}` and `ForgeError`
//! (auth, rate-limit, network, not-found)"; **T3** "Remote parsing via
//! `gix` remote URLs (https/ssh/scp-like, GHES hosts)"; **T4** "`gh auth
//! token` as an optional credential source" — resolved natively from the
//! environment and gh's own config file, never by spawning a process
//! (A1: no process spawning in forge code).
//!
//! Split from the former `forge_stub.rs` by M73; the H-031 cache shape
//! lives on in [`crate::forge_worker`].

use crate::forge_runs::ForgeRunJob;
use anyhow::Result;
use bstr::ByteSlice;

/// A forge repository identity parsed from a git remote URL (M73 T3):
/// `host` keeps the GHES host so non-github.com deployments resolve too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeRepoRef {
    /// API/web host, e.g. `github.com` or `ghe.acme.dev`.
    pub host: String,
    pub owner: String,
    pub repo: String,
}

/// Parses a git remote URL into a [`ForgeRepoRef`] through `gix::url`
/// (M73 T3): https, ssh, scp-like (`git@host:owner/repo.git`) and GHES
/// hosts. Local paths and non-repository URLs yield `None`.
#[must_use]
pub fn parse_remote(raw: &str) -> Option<ForgeRepoRef> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let url = gix::url::parse(trimmed.as_bytes().as_bstr()).ok()?;
    let host = url.host.as_deref()?.to_string();
    if host.is_empty() {
        return None;
    }
    // scp-like and ssh paths carry the `owner/repo` slug; strip the `.git`
    // suffix and any trailing slash the same way git normalizes them.
    let path = url.path.to_str_lossy();
    let slug = path.trim_matches('/');
    let slug = slug.strip_suffix(".git").unwrap_or(slug);
    let (owner, repo) = slug.split_once('/')?;
    if owner.is_empty() || repo.is_empty() || repo.contains('/') {
        return None;
    }
    Some(ForgeRepoRef {
        host,
        owner: owner.to_string(),
        repo: repo.to_string(),
    })
}

/// M25-compatible normalizer (the pinned property suite in
/// `tests/forge_url_properties.rs`): recognized github.com remotes map to
/// their HTTPS web URL, everything else stays empty — the M73-generalized
/// form for any host is [`parse_remote`] + [`ForgeRepoRef::web_url`].
#[must_use]
pub fn remote_to_github_url(raw: &str) -> String {
    parse_remote(raw).map_or_else(String::new, |parsed| {
        if parsed.host == "github.com" {
            parsed.web_url()
        } else {
            String::new()
        }
    })
}

impl ForgeRepoRef {
    /// The HTTPS web URL of the repository (http upgrades to https).
    #[must_use]
    pub fn web_url(&self) -> String {
        format!("https://{}/{}/{}", self.host, self.owner, self.repo)
    }

    /// The REST API root for the repository (M73 T2; GHES hosts carry
    /// `/api/v3`, github.com does not).
    #[must_use]
    pub fn api_root(&self) -> String {
        if self.host == "github.com" {
            format!("https://api.github.com/repos/{}/{}", self.owner, self.repo)
        } else {
            format!(
                "https://{}/api/v3/repos/{}/{}",
                self.host, self.owner, self.repo
            )
        }
    }
}

/// The typed forge failure taxonomy (M73 T1: auth, rate-limit, network,
/// not-found — plus transport timeout and protocol shape errors).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForgeError {
    /// 401/403 without a rate-limit signal: the credential is missing or
    /// rejected.
    Auth,
    /// 429 or an exhausted rate limit; `retry_after_secs` honours the
    /// server's `Retry-After` when present (M73 T2).
    RateLimit { retry_after_secs: Option<u64> },
    /// Connection or body failures.
    Network(String),
    /// 404: the repository or ref does not exist (or is private).
    NotFound(String),
    /// The request exceeded the configured deadline (M73 A1).
    Timeout,
    /// The response did not carry the expected JSON shape.
    Protocol(String),
    /// The provider does not implement this capability (M79 T1/T3: an
    /// undeclared verb degrades to this typed error — never a silent
    /// guess, INV-15).
    Unsupported(String),
}

impl std::fmt::Display for ForgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ForgeError::Auth => write!(f, "forge credential rejected or missing"),
            ForgeError::RateLimit { retry_after_secs } => match retry_after_secs {
                Some(secs) => write!(f, "forge rate limited; retry after {secs}s"),
                None => write!(f, "forge rate limited"),
            },
            ForgeError::Network(detail) => write!(f, "forge network failure: {detail}"),
            ForgeError::NotFound(detail) => write!(f, "forge resource not found: {detail}"),
            ForgeError::Timeout => write!(f, "forge request timed out"),
            ForgeError::Protocol(detail) => write!(f, "unexpected forge response: {detail}"),
            ForgeError::Unsupported(detail) => {
                write!(f, "forge capability not supported: {detail}")
            }
        }
    }
}

impl std::error::Error for ForgeError {}

/// Repository facts (M73 T1 `repo_info`): the default branch drives every
/// other query (A2: no `main` hard-coding).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeRepoInfo {
    pub default_branch: String,
    pub html_url: String,
}

/// The branch CI rollup (M73 T1 `branch_checks`): `state` keeps the
/// dashboard's vocabulary (`success` / `failure` / `pending` / empty when
/// the ref carries no checks).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChecksSummary {
    pub state: String,
}

/// The typed CI state of one branch (M75 T2: "Model
/// `CiState{pending, success, failure, neutral, unknown}`"). `Unknown` is the
/// honest answer when the forge carries no checks for the ref — never a
/// silent guess (INV-15).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiState {
    /// At least one check is queued or in progress.
    Pending,
    /// Every completed check succeeded.
    Success,
    /// At least one check failed (see [`BranchCi::failing_checks`]).
    Failure,
    /// Checks exist but none is pass/fail (skipped or neutral conclusions).
    Neutral,
    /// The forge carries no checks for the ref (or the ref cannot be
    /// resolved — a detached HEAD, M75 T4).
    Unknown,
}

impl CiState {
    /// The wire/dashboard vocabulary (lowercase, M75 T2).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            CiState::Pending => "pending",
            CiState::Success => "success",
            CiState::Failure => "failure",
            CiState::Neutral => "neutral",
            CiState::Unknown => "unknown",
        }
    }

    /// Parses the forge's rollup vocabulary (combined status: `success`,
    /// `failure`, `pending`, `error`; check conclusions) onto [`CiState`].
    #[must_use]
    pub fn parse(raw: &str) -> CiState {
        match raw {
            "success" => CiState::Success,
            "failure" | "error" | "timed_out" | "action_required" | "cancelled" => CiState::Failure,
            "pending" => CiState::Pending,
            "neutral" => CiState::Neutral,
            _ => CiState::Unknown,
        }
    }
}

/// One failed check on the branch (M75 A2: "Failing check names are
/// available to rules and context packs").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailingCheck {
    /// The check's display name (`lint`, `tests`, …).
    pub name: String,
    /// The check run's URL (deep link for the cockpit and context packs).
    pub html_url: String,
}

/// The full branch-level CI answer (M75 T1/T2): the checked-out branch's
/// state at its remote head, with the failing checks and their URLs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchCi {
    /// The branch the answer describes (checked-out branch or the default
    /// branch fallback, M75 T4).
    pub branch: String,
    /// The rollup state (M75 T2).
    pub state: CiState,
    /// The head commit the forge reported (`head_sha`), empty when unknown.
    pub head_sha: String,
    /// The failed checks with names and URLs (M75 A2).
    pub failing_checks: Vec<FailingCheck>,
}

/// One workflow run (M73 T1 `workflow_runs`), bounded by the provider's
/// page size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeWorkflowRun {
    pub id: u64,
    pub name: String,
    pub status: String,
    pub conclusion: String,
    pub html_url: String,
}

/// One issue (M73 T1 `issues`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeIssue {
    pub number: u64,
    pub title: String,
    pub html_url: String,
}

// ---------------------------------------------------------------------------
// M76 — pull-request awareness (`docs/milestones/M76.md`)
// ---------------------------------------------------------------------------

/// The lifecycle state of the branch's pull request (M76 A1 fixtures:
/// draft/open/merged/closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrState {
    /// Open, still marked draft (not ready for review).
    Draft,
    /// Open and ready for review.
    Open,
    /// Merged into the base branch (terminal).
    Merged,
    /// Closed without merging (terminal).
    Closed,
}

impl PrState {
    /// The dashboard vocabulary (lowercase, M76 T3 payloads).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            PrState::Draft => "draft",
            PrState::Open => "open",
            PrState::Merged => "merged",
            PrState::Closed => "closed",
        }
    }
}

/// The aggregated review decision (M76 T1). GitHub's documented semantics:
/// the last non-commented review per user decides, and a dismissed review
/// removes its author's vote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrReviewDecision {
    /// At least one approval stands and no newer changes-requested.
    Approved,
    /// The latest decisive review asks for changes.
    ChangesRequested,
    /// No decisive review yet (the cockpit nudges the agent's author).
    ReviewRequired,
}

impl PrReviewDecision {
    /// The dashboard vocabulary (lowercase).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            PrReviewDecision::Approved => "approved",
            PrReviewDecision::ChangesRequested => "changes_requested",
            PrReviewDecision::ReviewRequired => "review_required",
        }
    }
}

/// The mergeability answer (M76 T1): `clean`/`dirty` map onto
/// mergeable/conflicting, everything else stays honestly unknown (INV-15 —
/// branch protection or an unstable merge queue is not a conflict).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrMergeState {
    /// The branch merges cleanly.
    Mergeable,
    /// The forge reports a conflict with the base branch.
    Conflicting,
    /// Everything else (protection rules, unstable checks, unknown).
    Unknown,
}

impl PrMergeState {
    /// The dashboard vocabulary (lowercase).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            PrMergeState::Mergeable => "mergeable",
            PrMergeState::Conflicting => "conflicting",
            PrMergeState::Unknown => "unknown",
        }
    }
}

/// The open pull request for a branch (M76 T1). `review_decision` is `None`
/// when the provider could not compute it (honest unknown, INV-15);
/// `unresolved_comment_threads` is `None` when the forge does not expose
/// thread resolution — a provider that can answer fills the count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgePullRequest {
    pub number: u64,
    pub title: String,
    pub html_url: String,
    pub state: PrState,
    pub review_decision: Option<PrReviewDecision>,
    pub requested_reviewers: Vec<String>,
    pub unresolved_comment_threads: Option<u32>,
    pub merge_state: PrMergeState,
    pub labels: Vec<String>,
    /// The head branch the PR was found for (sanity echo).
    pub head_branch: String,
}

/// One review/merge event derived between two PR snapshots (M76 T3). The
/// `id` is stable per event (A2: "Notifications dedupe per PR event id")
/// so the daemon's seen-set suppresses repeats — INV-14 exactly-once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrEvent {
    /// Stable event id (`pr:{number}:{kind}` or
    /// `pr:{number}:review-requested:{login}`).
    pub id: String,
    pub kind: PrEventKind,
}

/// The event vocabulary (M76 T3: "review requested / approved / changes
/// requested / merged").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrEventKind {
    ReviewRequested,
    Approved,
    ChangesRequested,
    Merged,
}

impl PrEventKind {
    /// The notification headline fragment (M76 T3 copy rides the payload).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            PrEventKind::ReviewRequested => "review requested",
            PrEventKind::Approved => "approved",
            PrEventKind::ChangesRequested => "changes requested",
            PrEventKind::Merged => "merged",
        }
    }
}

/// Derives the PR events between the previous cached snapshot and the fresh
/// one (M76 T3). Rules:
/// - First sight (`previous` is `None` or a different PR) is the baseline —
///   no events, so daemon start-ups never storm the user.
/// - A transition into [`PrState::Merged`] fires exactly one
///   [`PrEventKind::Merged`] event (the state is terminal; re-deriving with
///   the merged snapshot yields nothing).
/// - A review-decision transition fires one event per new decision.
/// - Newly requested reviewers each fire a per-login event.
///
/// The same snapshot pair always derives the same event ids (pure).
#[must_use]
pub fn pr_events(previous: Option<&ForgePullRequest>, current: &ForgePullRequest) -> Vec<PrEvent> {
    let Some(previous) = previous else {
        return Vec::new();
    };
    if previous.number != current.number {
        return Vec::new();
    }
    let mut events: Vec<PrEvent> = Vec::new();
    let base = format!("pr:{}", current.number);
    if previous.state != PrState::Merged && current.state == PrState::Merged {
        events.push(PrEvent {
            id: format!("{base}:merged"),
            kind: PrEventKind::Merged,
        });
    }
    if previous.review_decision != current.review_decision {
        // A reset to `review_required` is the absence of a decision — not an
        // event.
        let event = match current.review_decision {
            Some(PrReviewDecision::Approved) => Some((PrEventKind::Approved, "approved")),
            Some(PrReviewDecision::ChangesRequested) => {
                Some((PrEventKind::ChangesRequested, "changes-requested"))
            }
            _ => None,
        };
        if let Some((kind, id)) = event {
            events.push(PrEvent {
                id: format!("{base}:{id}"),
                kind,
            });
        }
    }
    for reviewer in &current.requested_reviewers {
        if !previous.requested_reviewers.contains(reviewer) {
            events.push(PrEvent {
                id: format!("{base}:review-requested:{reviewer}"),
                kind: PrEventKind::ReviewRequested,
            });
        }
    }
    events
}

/// The forge data seam (M73 T1). One provider instance per host; every
/// method is async and may be called from the daemon's runtime (INV-01:
/// the caller keeps the blocking out of the state lock).
#[async_trait::async_trait]
pub trait Forge: Send + Sync {
    /// The capability set this provider declares (M79 T1: "capability
    /// reporting — not every provider supports every feature"). The
    /// conformance suite gates on it, the matrix renders it and the UI
    /// degrades gracefully when a verb is absent (M79 A1/T3, INV-15: a
    /// declaration, never a guess).
    fn capabilities(&self) -> crate::forge_capabilities::ForgeCapabilities;
    /// Repository facts (default branch, web URL).
    async fn repo_info(&self, repo: &ForgeRepoRef) -> Result<ForgeRepoInfo, ForgeError>;
    /// The repository's default branch (A2: `master`/`trunk` work too).
    async fn default_branch(&self, repo: &ForgeRepoRef) -> Result<String, ForgeError> {
        Ok(self.repo_info(repo).await?.default_branch)
    }
    /// CI rollup for one branch (A2: the branch is a parameter, never a
    /// hard-wired `main`).
    async fn branch_checks(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<ChecksSummary, ForgeError>;
    /// The typed branch-level CI (M75 T1/T2): check runs and statuses for
    /// the branch's remote head, with failing check names and URLs. The
    /// default implementation degrades to the M73 rollup vocabulary — a
    /// provider may override it with its check-runs endpoint.
    async fn branch_ci(&self, repo: &ForgeRepoRef, branch: &str) -> Result<BranchCi, ForgeError> {
        let summary = self.branch_checks(repo, branch).await?;
        Ok(BranchCi {
            branch: branch.to_string(),
            state: CiState::parse(&summary.state),
            head_sha: String::new(),
            failing_checks: Vec::new(),
        })
    }
    /// Recent merged pull requests for one branch (dashboard receipts).
    async fn pull_requests(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<Vec<braid_model::MergedPr>, ForgeError>;
    /// The pull request for one head branch (M76 T1): the open/draft PR
    /// when one exists, else the latest merged/closed one; `Ok(None)` when
    /// the branch carries no PR (honest absence). The default implementation
    /// answers `None` — providers opt in.
    async fn pull_request_for_branch(
        &self,
        _repo: &ForgeRepoRef,
        _branch: &str,
    ) -> Result<Option<ForgePullRequest>, ForgeError> {
        Ok(None)
    }
    /// Recent workflow runs for one branch (M81 groundwork).
    async fn workflow_runs(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<Vec<ForgeWorkflowRun>, ForgeError>;
    /// The jobs of one workflow run (M81 T1): names, URLs and the failed
    /// flag — the failing-job source for the monitor's events. The default
    /// implementation answers no jobs; providers opt in per endpoint.
    async fn workflow_run_jobs(
        &self,
        _repo: &ForgeRepoRef,
        _run_id: u64,
    ) -> Result<Vec<ForgeRunJob>, ForgeError> {
        Ok(Vec::new())
    }
    /// Open issues.
    async fn issues(&self, repo: &ForgeRepoRef) -> Result<Vec<ForgeIssue>, ForgeError>;
}

/// The PR action verbs (M76 T2: "open PR, copy URL, mark ready, request
/// review (confirmation), enable auto-merge where permitted"). Open/copy
/// are client-side (`html_url`) — only the forge-backed mutations live
/// here. Providers implement the subset they support; the confirmation
/// prompt is the caller's responsibility (INV-12: reversible-by-default
/// does not apply to forge-side actions, so they are explicit and scoped).
#[async_trait::async_trait]
pub trait ForgePrActions: Send + Sync {
    /// Marks a draft PR ready for review (`PATCH /pulls/{n}`).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses the mutation.
    async fn mark_pr_ready(&self, repo: &ForgeRepoRef, number: u64) -> Result<(), ForgeError>;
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
    ) -> Result<(), ForgeError>;
    /// Enables auto-merge with `merge_method` (`PUT …/auto-merge`).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses the mutation.
    async fn enable_pr_auto_merge(
        &self,
        repo: &ForgeRepoRef,
        number: u64,
        merge_method: &str,
    ) -> Result<(), ForgeError>;
}

/// The workflow-run action verbs (M81 T2/A2): the cockpit's re-run button
/// ("Re-run failed jobs (confirm)"). The confirmation prompt is the
/// caller's responsibility (INV-12). A 403 means the credential lacks the
/// required scope (GitHub's `workflow`, GitLab's `api`) and surfaces as
/// [`ForgeError::Auth`] — one actionable re-auth signal, never a retry
/// loop (A2: "handles 403 gracefully").
#[async_trait::async_trait]
pub trait ForgeRunActions: Send + Sync {
    /// Re-runs only the failed jobs of one run
    /// (`POST …/actions/runs/{id}/rerun-failed-jobs` on GitHub,
    /// `POST …/pipelines/{id}/retry` on GitLab).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses the mutation
    /// (`Auth` on 403 — the token scope is insufficient).
    async fn rerun_failed_jobs(&self, repo: &ForgeRepoRef, run_id: u64) -> Result<(), ForgeError>;
}

/// Resolves the GitHub credential the M73 T4 way: the environment first
/// (`GH_TOKEN`, then `GITHUB_TOKEN`), then the gh CLI's own config file
/// (`oauth_token` in `hosts.yml`) — read as data, never executed (INV-11),
/// and never spawned (A1).
#[must_use]
pub fn resolve_github_token() -> Option<String> {
    if let Ok(token) = std::env::var("GH_TOKEN")
        && !token.trim().is_empty()
    {
        return Some(token.trim().to_string());
    }
    if let Ok(token) = std::env::var("GITHUB_TOKEN")
        && !token.trim().is_empty()
    {
        return Some(token.trim().to_string());
    }
    let hosts = dirs::home_dir()?
        .join(".config")
        .join("gh")
        .join("hosts.yml");
    let content = std::fs::read_to_string(hosts).ok()?;
    parse_gh_hosts_token(&content)
}

/// Extracts the first `oauth_token:` value from a gh `hosts.yml` body
/// (pure; the file never leaves the machine — M73 T4 keeps `gh` as a
/// credential source without shelling out).
#[must_use]
pub fn parse_gh_hosts_token(content: &str) -> Option<String> {
    content.lines().find_map(|line| {
        let line = line.trim();
        line.strip_prefix("oauth_token:")
            .map(|rest| rest.trim().trim_matches('"').to_string())
            .filter(|token| !token.is_empty())
    })
}
