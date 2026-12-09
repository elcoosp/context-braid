//! The M80 branch-issue cache (`docs/milestones/M80.md` T2/T3): the
//! issues/tickets the branch name, PR title and HEAD commit reference,
//! fetched through the forge `issue()` verb and the optional
//! Linear/Jira connectors, refreshed alongside the other forge fields by
//! the same worker cycle. Semantics carried over from H-031: last-good
//! data survives failed refreshes, the entry set is bounded (INV-13) and
//! the gate (`[issue_links].enabled`, M80 A2) is off by default — a
//! disabled gate fetches nothing.

use crate::forge::{Forge, ForgeIssue, ForgeRepoRef};
use crate::issue_connectors::{IssueConnector, JiraConnector, LinearConnector};
use braid_model::issues::{IssueKey, IssueLinkConfig, IssueSystem};
use braid_model::{IssueLinkPayload, parse_issue_keys};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

/// INV-13: the branch-issue cache holds a bounded number of repositories.
const BRANCH_ISSUE_CACHE_CAP: usize = 256;

/// The bounded per-repository branch-issue cache (INV-13).
#[derive(Debug, Default)]
pub struct IssueCache {
    entries: Mutex<HashMap<String, Vec<IssueLinkPayload>>>,
}

impl IssueCache {
    /// An empty cache (tests start isolated; production shares the global).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The cached payload list, when one was stored.
    #[must_use]
    pub fn get(&self, repo_key: &str) -> Option<Vec<IssueLinkPayload>> {
        let entries = self.entries.lock().ok()?;
        entries.get(repo_key).cloned()
    }

    /// Stores one refresh (H-031: last-good replacement only — a failed
    /// refresh never wipes the previous entry).
    fn store(&self, repo_key: &str, payloads: Vec<IssueLinkPayload>) {
        if let Ok(mut entries) = self.entries.lock() {
            if entries.len() >= BRANCH_ISSUE_CACHE_CAP && !entries.contains_key(repo_key) {
                entries.clear(); // INV-13: bounded cache, full reset is safe
            }
            entries.insert(repo_key.to_string(), payloads);
        }
    }
}

/// The production branch-issue cache (shared by the refresh cycle and the
/// dashboard's non-blocking reads).
fn issue_cache() -> &'static IssueCache {
    static CACHE: OnceLock<IssueCache> = OnceLock::new();
    CACHE.get_or_init(IssueCache::new)
}

/// The `[issue_links]` gate the config watcher publishes (M80 A2: off by
/// default — the worker fetches nothing until the user enables it).
fn settings() -> &'static RwLock<IssueLinkConfig> {
    static SETTINGS: OnceLock<RwLock<IssueLinkConfig>> = OnceLock::new();
    SETTINGS.get_or_init(|| RwLock::new(IssueLinkConfig::default()))
}

/// Publishes the `[issue_links]` config section into the worker (the
/// `set_forge_offline` convention). While `enabled` is `false` the
/// refresh path answers an empty list without any network traffic.
pub fn set_issue_link_settings(config: &IssueLinkConfig) {
    if let Ok(mut guard) = settings().write() {
        *guard = config.clone();
    }
}

/// The current gate settings (a cheap clone — INV-01: the config never
/// rides a lock across the fetch awaits).
fn issue_link_settings() -> IssueLinkConfig {
    settings()
        .read()
        .map_or_else(|_| IssueLinkConfig::default(), |guard| guard.clone())
}

/// The cached branch-issue payload list for `repo_key` (the repository
/// path) — the dashboard's non-blocking read; empty before the first
/// enabled refresh.
#[must_use]
pub fn cached_branch_issues(repo_key: &str) -> Vec<IssueLinkPayload> {
    issue_cache().get(repo_key).unwrap_or_default()
}

/// Converts the parsed keys plus whatever the connectors fetched into the
/// dashboard payloads (M80 A1: key + system always; title/state/url when
/// the source answered — an unfetched key surfaces key-only, INV-15).
/// Pure and deterministic: first-seen key order, one payload per key.
#[must_use]
pub fn issue_link_payloads(
    keys: &[IssueKey],
    fetched: &BTreeMap<String, ForgeIssue>,
) -> Vec<IssueLinkPayload> {
    keys.iter()
        .map(|key| {
            let issue = fetched.get(&key.key);
            IssueLinkPayload {
                key: key.key.clone(),
                system: key.system.as_str().to_string(),
                title: issue.map_or_else(String::new, |issue| issue.title.clone()),
                state: issue.map_or_else(String::new, |issue| issue.state.as_str().to_string()),
                url: issue.map_or_else(String::new, |issue| issue.html_url.clone()),
            }
        })
        .collect()
}

impl super::ForgeRefresher {
    /// Refreshes the branch's linked issues (M80 T2/T3): parse the keys
    /// from the branch name, the HEAD commit subject and the cached PR
    /// title, then fetch title/state per key through the forge verb and
    /// the optional connectors. The gate (`[issue_links].enabled`, A2)
    /// off by default answers an empty list with zero network traffic.
    ///
    /// # Errors
    ///
    /// Returns the transport/repository error when the forge refuses or
    /// the repository carries no forge remote.
    pub async fn refresh_branch_issues(
        &self,
        repo_path: &Path,
    ) -> anyhow::Result<Vec<IssueLinkPayload>> {
        let result = self.refresh_branch_issues_inner(repo_path).await;
        let key = repo_path.to_string_lossy().into_owned();
        match &result {
            Ok(_) => crate::forge_freshness::record_success(
                crate::forge_freshness::Field::BranchIssues,
                &key,
            ),
            Err(err) => crate::forge_freshness::record_failure(
                crate::forge_freshness::Field::BranchIssues,
                &key,
                err,
            ),
        }
        result
    }

    /// The refresh body ([`ForgeRefresher::refresh_branch_issues`] wraps
    /// it with the M88 freshness recording).
    async fn refresh_branch_issues_inner(
        &self,
        repo_path: &Path,
    ) -> anyhow::Result<Vec<IssueLinkPayload>> {
        let config = issue_link_settings();
        if !config.enabled {
            // M80 A2: the gate is off — nothing dials out, the honest
            // answer is an empty list (the freshness records the local,
            // deliberate resolution like the detached-CI case).
            return Ok(Vec::new());
        }
        let repo = gix::discover(repo_path)?;
        let Some(raw_url) = crate::status::read_default_remote_url(&repo) else {
            anyhow::bail!("repository carries no forge remote");
        };
        let Some(repo_ref) = crate::forge_registry::parse_remote_for_registry(&raw_url) else {
            anyhow::bail!("remote '{raw_url}' is not a forge repository");
        };
        // The evidence text: the checked-out branch (or the default-branch
        // fallback; a detached HEAD has no branch to name), the HEAD
        // subject and the cached PR title.
        let branch_text = match super::resolve_branch_source(repo_path)? {
            super::BranchSource::Detached => String::new(),
            super::BranchSource::CheckedOut(branch) => branch,
            super::BranchSource::DefaultBranch => self
                .forge
                .default_branch(&repo_ref)
                .await
                .map_err(anyhow::Error::new)?,
        };
        let head_text = match repo.head_commit() {
            Ok(commit) => commit
                .message()
                .ok()
                .map_or_else(String::new, |message| message.summary().to_string()),
            Err(_) => String::new(),
        };
        let pr_title = super::cached_branch_pr(&repo_path.to_string_lossy())
            .map_or_else(String::new, |pr| pr.title);
        let combined = format!("{branch_text}\n{head_text}\n{pr_title}");
        self.refresh_branch_issues_with(repo_path, &repo_ref, &combined, &config, &self.forge)
            .await
    }

    /// The dependency-injected variant of
    /// [`ForgeRefresher::refresh_branch_issues`] (M76 convention): callers
    /// that already resolved the [`ForgeRepoRef`] and hold a specific
    /// [`Forge`] (tests with a mock, the daemon with a per-host provider)
    /// refresh the same production cache explicitly. `text` carries the
    /// branch/PR/commit evidence the keys are parsed from; `config` the
    /// published `[issue_links]` section.
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses.
    pub async fn refresh_branch_issues_with(
        &self,
        repo_path: &Path,
        repo_ref: &ForgeRepoRef,
        text: &str,
        config: &IssueLinkConfig,
        forge: &Arc<dyn Forge>,
    ) -> anyhow::Result<Vec<IssueLinkPayload>> {
        let keys = parse_issue_keys(text, config);
        // The optional connectors are built once per refresh (A2: absent
        // endpoints never construct a client).
        let linear = config
            .linear
            .as_ref()
            .filter(|endpoint| endpoint.is_configured())
            .map(|endpoint| LinearConnector::new(&endpoint.base, &endpoint.token));
        let jira = config
            .jira
            .as_ref()
            .filter(|endpoint| endpoint.is_configured())
            .map(|endpoint| JiraConnector::new(&endpoint.base, &endpoint.token));
        let mut fetched: BTreeMap<String, ForgeIssue> = BTreeMap::new();
        for key in &keys {
            match key.system {
                IssueSystem::GitHub => {
                    let number = key.key.trim_start_matches('#').parse::<u64>();
                    if let Ok(number) = number
                        && let Ok(issue) = forge.issue(repo_ref, number).await
                    {
                        fetched.insert(key.key.clone(), issue);
                    }
                }
                IssueSystem::Linear => {
                    if let Some(connector) = &linear
                        && let Ok(issue) = connector.fetch(&key.key).await
                    {
                        fetched.insert(key.key.clone(), issue);
                    }
                }
                IssueSystem::Jira => {
                    if let Some(connector) = &jira
                        && let Ok(issue) = connector.fetch(&key.key).await
                    {
                        fetched.insert(key.key.clone(), issue);
                    }
                }
                // Custom prefixes have no connector: the key surfaces
                // key-only (INV-15 — the reference is real, its state is
                // unknown).
                IssueSystem::Custom => {}
            }
        }
        let payloads = issue_link_payloads(&keys, &fetched);
        issue_cache().store(&repo_path.to_string_lossy(), payloads.clone());
        Ok(payloads)
    }
}
