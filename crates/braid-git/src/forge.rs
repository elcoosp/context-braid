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

/// The forge data seam (M73 T1). One provider instance per host; every
/// method is async and may be called from the daemon's runtime (INV-01:
/// the caller keeps the blocking out of the state lock).
#[async_trait::async_trait]
pub trait Forge: Send + Sync {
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
    /// Recent workflow runs for one branch (M81 groundwork).
    async fn workflow_runs(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<Vec<ForgeWorkflowRun>, ForgeError>;
    /// Open issues.
    async fn issues(&self, repo: &ForgeRepoRef) -> Result<Vec<ForgeIssue>, ForgeError>;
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
