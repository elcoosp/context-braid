//! The async Azure DevOps provider (M79 T1, `docs/milestones/M79.md`):
//! `dev.azure.com` / `ssh.dev.azure.com` / legacy `visualstudio.com`
//! remotes behind the M73 [`Forge`] seam, riding the shared
//! [`crate::forge_http`] transport. The pure fixture mappings live next
//! to the provider so the conformance battery and the
//! `forge_providers_criterion` bench pin them.
//!
//! Plan contract (quoted for plan-fidelity) — **T1** "Implement providers
//! behind the same trait with feature flags and capability reporting (not
//! every provider supports every feature)": the git/build/PR surfaces are
//! declared; the work-item (issue) surface is not mapped onto the
//! [`ForgeIssue`] shape and the build queue has no failed-jobs-only
//! re-run, so both stay undeclared and degrade to
//! [`ForgeError::Unsupported`] (INV-15) — see
//! [`crate::forge_capabilities::azure_devops_capabilities`].
//!
//! Auth (T1 token chain): a personal access token rides
//! `Authorization: Bearer`, resolved from the vault (M74) when supplied
//! and `AZURE_DEVOPS_TOKEN` otherwise. Azure remotes carry four path
//! segments, so [`AzureDevOpsForge::parse_remote`] maps
//! `org/project/_git/repo` (https) and `v3/org/project/repo` (ssh) onto
//! `owner = "org/project"`.

use crate::forge::{
    BranchCi, ChecksSummary, CiState, Forge, ForgeError, ForgeIssue, ForgePullRequest,
    ForgeRepoInfo, ForgeRepoRef, ForgeWorkflowRun,
};
use crate::forge_capabilities::azure_devops_capabilities;
use crate::forge_github::ForgeConfig;
use crate::forge_http::{ForgeHttp, TokenHeader};
use crate::vault::{ForgeVault, ResolvedCredential};
use bstr::ByteSlice;
use serde_json::Value;

/// Page size for list endpoints (bounded payloads, INV-13) — the M73
/// convention.
pub(crate) const PAGE_SIZE: u32 = 10;

/// The REST API version every request pins (recorded fixture shapes).
const API_VERSION: &str = "7.1";

/// The Azure DevOps REST provider (M79 T1). One instance per
/// organization/project pair — the base is the collection root
/// (`https://dev.azure.com` or a mock's root); the `org/project` scope
/// rides the parsed [`ForgeRepoRef::owner`].
pub struct AzureDevOpsForge {
    http: ForgeHttp,
    /// M77 T2 convention: how many merged receipts one refresh carries.
    receipts_limit: usize,
}

impl AzureDevOpsForge {
    /// A provider for `base` with the default config, scoped to the
    /// organization/project pair `repo` carries (`owner = "org/project"`;
    /// the ssh and https remote shapes both parse onto it).
    #[must_use]
    pub fn with_config(base: &str, config: &ForgeConfig, repo: &ForgeRepoRef) -> Self {
        Self::with_token(base, config, repo, resolve_azure_chain(None))
    }

    /// A provider with an explicit credential (tests, per-host vault
    /// accounts). Tokens ride `Authorization: Bearer`.
    #[must_use]
    pub fn with_token(
        base: &str,
        config: &ForgeConfig,
        repo: &ForgeRepoRef,
        credential: Option<ResolvedCredential>,
    ) -> Self {
        let mut http = ForgeHttp::new(base, config, credential, TokenHeader::Bearer);
        // The project scope rides the transport's base: every REST path
        // below starts with `{org}/{project}`.
        http.base = format!("{}/{}", http.base.trim_end_matches('/'), repo.owner);
        Self {
            http,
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

    /// Parses an Azure DevOps remote: https
    /// (`https://user@dev.azure.com/org/project/_git/repo`) and ssh
    /// (`git@ssh.dev.azure.com:v3/org/project/repo`) map onto
    /// `owner = "org/project"`, `repo = repo`. Non-Azure URLs answer
    /// `None` — never guessed (INV-15).
    #[must_use]
    pub fn parse_remote(raw: &str) -> Option<ForgeRepoRef> {
        let url = gix::url::parse(raw.trim().as_bytes().as_bstr()).ok()?;
        let host = url.host.as_deref()?.to_string();
        let azure_host = host == "dev.azure.com"
            || host == "ssh.dev.azure.com"
            || host.ends_with(".visualstudio.com");
        if !azure_host {
            return None;
        }
        let path = url.path.to_str_lossy();
        let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
        // https: `org/project/_git/repo`; ssh: `v3/org/project/repo`.
        let (org, project, repo_name) = match segments.as_slice() {
            [org, project, "_git", repo_name] | ["v3", org, project, repo_name] => {
                (*org, *project, *repo_name)
            }
            _ => return None,
        };
        if org.is_empty() || project.is_empty() || repo_name.is_empty() {
            return None;
        }
        Some(ForgeRepoRef {
            host,
            owner: format!("{org}/{project}"),
            repo: repo_name.to_string(),
        })
    }

    /// The cockpit deep link for the parsed repo (the shared web-URL
    /// shape).
    #[must_use]
    pub fn web_url(repo: &ForgeRepoRef) -> String {
        format!("https://{}/{}/_git/{}", repo.host, repo.owner, repo.repo)
    }

    /// One REST path under the scoped transport base with the pinned API
    /// version.
    fn api(path: &str) -> String {
        format!("{path}?api-version={API_VERSION}")
    }

    /// Resolves the branch's head object id (`refs?filter=heads/{branch}`),
    /// the commit the status pages key on.
    async fn branch_head_sha(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<String, ForgeError> {
        let body = self
            .http
            .get(&Self::api(&format!(
                "/_apis/git/repositories/{}/refs?filter=heads/{branch}",
                repo.repo
            )))
            .await?;
        body.get("value")
            .and_then(Value::as_array)
            .and_then(|rows| rows.first())
            .and_then(|row| row.get("objectId"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| ForgeError::Protocol("missing refs objectId".into()))
    }

    /// The commit-status page for one commit.
    async fn commit_statuses(&self, repo: &ForgeRepoRef, sha: &str) -> Result<Value, ForgeError> {
        self.http
            .get(&Self::api(&format!(
                "/_apis/git/repositories/{}/statuses/{sha}",
                repo.repo
            )))
            .await
    }
}

/// The pure Azure DevOps token chain (the M73 T4 shape): the vault
/// resolution happens in [`resolve_azure_chain`]; the environment
/// candidate is `AZURE_DEVOPS_TOKEN`.
#[must_use]
pub fn pick_azure_token(azure_token: Option<&str>) -> Option<String> {
    azure_token
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// The live Azure DevOps token chain: vault account first (when a vault
/// is supplied), then `AZURE_DEVOPS_TOKEN`.
#[must_use]
pub fn resolve_azure_chain(vault: Option<&ForgeVault>) -> Option<ResolvedCredential> {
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
    let token = std::env::var("AZURE_DEVOPS_TOKEN").ok();
    pick_azure_token(token.as_deref()).map(|token| ResolvedCredential {
        token,
        source: crate::vault::CredentialSource::EnvVar("AZURE_DEVOPS_TOKEN"),
    })
}

#[async_trait::async_trait]
impl Forge for AzureDevOpsForge {
    fn capabilities(&self) -> crate::forge_capabilities::ForgeCapabilities {
        azure_devops_capabilities()
    }

    async fn repo_info(&self, repo: &ForgeRepoRef) -> Result<ForgeRepoInfo, ForgeError> {
        let body = self
            .http
            .get(&Self::api(&format!(
                "/_apis/git/repositories/{}",
                repo.repo
            )))
            .await?;
        let default_branch = body
            .get("defaultBranch")
            .and_then(Value::as_str)
            .and_then(|refs| refs.strip_prefix("refs/heads/"))
            .ok_or_else(|| ForgeError::Protocol("missing defaultBranch".into()))?
            .to_string();
        let html_url = body
            .get("webUrl")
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
        let state = Self::rollup_statuses(&body);
        Ok(ChecksSummary { state })
    }

    /// The typed branch-level CI over the per-commit status page: a failed
    /// page collects its failing context names; a ref with no statuses
    /// reports [`CiState::Unknown`] — never a silent guess (INV-15). The
    /// head sha renders abbreviated (the dashboard's seven-char form).
    async fn branch_ci(&self, repo: &ForgeRepoRef, branch: &str) -> Result<BranchCi, ForgeError> {
        let sha = self.branch_head_sha(repo, branch).await?;
        let body = self.commit_statuses(repo, &sha).await?;
        let rollup = Self::rollup_statuses(&body);
        let state = if rollup.is_empty() {
            CiState::Unknown
        } else {
            match rollup.as_str() {
                "failure" => CiState::Failure,
                "pending" => CiState::Pending,
                _ => CiState::Success,
            }
        };
        let failing_checks = if state == CiState::Failure {
            Self::map_failing_contexts(&body)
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
            .get(&Self::api(&format!(
                "/_apis/git/repositories/{}/pullrequests?searchCriteria.status=completed&searchCriteria.targetBranchName=refs/heads/{branch}&$top={}",
                repo.repo, self.receipts_limit
            )))
            .await?;
        Ok(Self::map_completed_prs(&body, self.receipts_limit))
    }

    /// The branch→PR query with the reviewer votes; a branch with no PR
    /// answers honestly `None`.
    async fn pull_request_for_branch(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<Option<ForgePullRequest>, ForgeError> {
        let body = self
            .http
            .get(&Self::api(&format!(
                "/_apis/git/repositories/{}/pullrequests?searchCriteria.status=active&searchCriteria.sourceBranchName=refs/heads/{branch}&$top={PAGE_SIZE}",
                repo.repo
            )))
            .await?;
        let row = body
            .get("value")
            .and_then(Value::as_array)
            .and_then(|rows| rows.first())
            .and_then(Self::map_active_pr);
        Ok(row)
    }

    /// Builds are Azure's workflow runs (T2: builds ↔ check suite).
    async fn workflow_runs(
        &self,
        _repo: &ForgeRepoRef,
        branch: &str,
    ) -> Result<Vec<ForgeWorkflowRun>, ForgeError> {
        let body = self
            .http
            .get(&Self::api(&format!(
                "/_apis/build/builds?branchName=refs/heads/{branch}&queryOrder=queueTimeDescending&$top={PAGE_SIZE}"
            )))
            .await?;
        Ok(Self::map_builds_to_runs(&body))
    }

    /// The failed tasks of one build (M81 T1) ride the build timeline.
    async fn workflow_run_jobs(
        &self,
        _repo: &ForgeRepoRef,
        run_id: u64,
    ) -> Result<Vec<crate::forge_runs::ForgeRunJob>, ForgeError> {
        let body = self
            .http
            .get(&Self::api(&format!(
                "/_apis/build/builds/{run_id}/timeline"
            )))
            .await?;
        Ok(Self::map_timeline_jobs(&body))
    }

    /// The work-item surface is not mapped onto the issue shape — the
    /// typed [`ForgeError::Unsupported`] is the honest answer (M79 T1/T3,
    /// INV-15), never an empty list that would mask a real absence.
    async fn issues(&self, _repo: &ForgeRepoRef) -> Result<Vec<ForgeIssue>, ForgeError> {
        Err(ForgeError::Unsupported(
            "azure-devops work items are not mapped onto the issue shape".into(),
        ))
    }
}

/// The M143 PR create seam is not implemented for this provider yet —
/// the default [`crate::forge_write::ForgePrCreate`] body answers
/// `Unsupported` (M79 T3: the capability is a declaration, never a
/// guess, INV-15).
impl crate::forge_write::ForgePrCreate for AzureDevOpsForge {}
