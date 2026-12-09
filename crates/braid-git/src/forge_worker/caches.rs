//! Mechanical M1 A3 split from `forge_worker.rs` (the source-file budget, `docs/milestones/M1.md` A3); public paths are unchanged — `forge_worker.rs` re-exports these items.

use super::ForgeRefresher;
use crate::forge::{BranchCi, CiState, Forge, ForgeRepoRef};
use braid_model::BranchCiPayload;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// M75 T1: an actively refreshed repository's branch CI stays fresh for
/// 30 s ("TTL (30 s active, 5 min idle)").
const CI_ACTIVE_TTL: Duration = Duration::from_secs(30);
/// M75 T1: an idle repository's branch CI stays fresh for 5 min.
const CI_IDLE_TTL: Duration = Duration::from_secs(300);
/// M75 T1: a repository counts as active while refresh triggers arrive
/// within this window.
const CI_ACTIVITY_WINDOW: Duration = Duration::from_secs(300);
/// INV-13: the branch-CI cache holds a bounded number of repositories.
const CI_CACHE_CAP: usize = 256;

/// One cached branch-CI answer: the value plus the T1 bookkeeping (when it
/// was fetched, when the repository was last refreshed).
#[derive(Debug, Clone)]
struct CiEntry {
    ci: BranchCi,
    fetched_at: Instant,
    last_activity: Instant,
}

/// The M75 T1 branch-CI cache: entries stay fresh for the *active* TTL while
/// refresh triggers keep arriving within the activity window, and for the
/// *idle* TTL otherwise ("TTL (30 s active, 5 min idle)"). Injected TTLs
/// shrink in tests; production uses the plan constants. The entry set is
/// bounded (INV-13).
pub struct CiCache {
    entries: Mutex<HashMap<String, CiEntry>>,
    active_ttl: Duration,
    idle_ttl: Duration,
    activity_window: Duration,
}

impl CiCache {
    /// A cache with explicit TTLs (tests shrink the plan's 30 s / 5 min /
    /// 5 min trio).
    #[must_use]
    pub fn new(active_ttl: Duration, idle_ttl: Duration, activity_window: Duration) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            active_ttl,
            idle_ttl,
            activity_window,
        }
    }

    /// Returns the cached answer when it is still fresh under the T1 rule.
    /// `branch` must match the cached answer's branch — a checkout switch
    /// invalidates the entry rather than serving stale data.
    #[must_use]
    pub fn get(&self, repo_key: &str, branch: &str) -> Option<BranchCi> {
        let entries = self.entries.lock().ok()?;
        let entry = entries.get(repo_key)?;
        if entry.ci.branch != branch {
            return None;
        }
        let ttl = if entry.last_activity.elapsed() < self.activity_window {
            self.active_ttl
        } else {
            self.idle_ttl
        };
        (entry.fetched_at.elapsed() < ttl).then(|| entry.ci.clone())
    }

    /// Fetches the branch CI through `forge` and stores it, marking the
    /// repository active (T1: a refresh trigger re-arms the active TTL).
    /// M88 T1: the `branch_ci` field's freshness records the outcome.
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses; the previous
    /// entry keeps being served (last-good, H-031 contract).
    pub async fn refresh(
        &self,
        repo_key: &str,
        repo: &ForgeRepoRef,
        branch: &str,
        forge: &Arc<dyn Forge>,
    ) -> anyhow::Result<()> {
        let result = forge.branch_ci(repo, branch).await;
        match &result {
            Ok(ci) => {
                if let Ok(mut entries) = self.entries.lock() {
                    if entries.len() > CI_CACHE_CAP {
                        entries.clear(); // INV-13: bounded cache, full reset is safe
                    }
                    let now = Instant::now();
                    entries.insert(
                        repo_key.to_string(),
                        CiEntry {
                            ci: ci.clone(),
                            fetched_at: now,
                            last_activity: now,
                        },
                    );
                }
                crate::forge_freshness::record_success(
                    crate::forge_freshness::Field::BranchCi,
                    repo_key,
                );
                Ok(())
            }
            Err(err) => {
                let wrapped = anyhow::Error::new(err.clone());
                crate::forge_freshness::record_failure(
                    crate::forge_freshness::Field::BranchCi,
                    repo_key,
                    &wrapped,
                );
                Err(wrapped)
            }
        }
    }
}

/// The production cache (M75 T1 plan TTLs: 30 s active, 5 min idle).
fn ci_cache() -> &'static CiCache {
    static CACHE: OnceLock<CiCache> = OnceLock::new();
    CACHE.get_or_init(|| CiCache::new(CI_ACTIVE_TTL, CI_IDLE_TTL, CI_ACTIVITY_WINDOW))
}

/// Reads the cached branch CI for `repo_key` (the repository path) when it
/// is still fresh under the T1 rule — the dashboard's non-blocking read.
#[must_use]
pub fn cached_branch_ci(repo_key: &str) -> Option<BranchCi> {
    let cache = ci_cache();
    let entries = cache.entries.lock().ok()?;
    let entry = entries.get(repo_key)?;
    let ttl = if entry.last_activity.elapsed() < cache.activity_window {
        cache.active_ttl
    } else {
        cache.idle_ttl
    };
    (entry.fetched_at.elapsed() < ttl).then(|| entry.ci.clone())
}

/// Which ref a repository's CI answer describes (M75 T4). `pub(crate)`:
/// the M81 run monitor (`crate::forge_runs`) resolves the same branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchSource {
    /// The checked-out branch has upstream tracking; the forge resolves its
    /// remote head (pushes flip the status with no local change, A1).
    CheckedOut(String),
    /// No upstream (or no forge branch): fall back to the default branch.
    DefaultBranch,
    /// A detached HEAD: the honest answer is `unknown` (INV-15).
    Detached,
}

/// Resolves which branch the CI query should target (M75 T1/T4): the
/// checked-out branch when it tracks an upstream, the default branch
/// otherwise, and `Detached` on a bare HEAD.
pub fn resolve_branch_source(repo_path: &Path) -> anyhow::Result<BranchSource> {
    let repo = gix::discover(repo_path)?;
    let Some(reference) = repo.head_name().ok().flatten() else {
        return Ok(BranchSource::Detached);
    };
    let branch = reference.shorten().to_string();
    let has_upstream = repo
        .config_snapshot()
        .string_by("branch", branch.as_str(), "merge")
        .is_some();
    Ok(if has_upstream {
        BranchSource::CheckedOut(branch)
    } else {
        BranchSource::DefaultBranch
    })
}

/// Converts a [`BranchCi`] into the dashboard payload (M75 T3).
#[must_use]
pub fn branch_ci_payload(ci: &BranchCi) -> BranchCiPayload {
    BranchCiPayload {
        branch: ci.branch.clone(),
        state: ci.state.as_str().to_string(),
        head_sha: ci.head_sha.clone(),
        failing_checks: ci
            .failing_checks
            .iter()
            .map(|check| braid_model::BranchCiCheck {
                name: check.name.clone(),
                url: check.html_url.clone(),
            })
            .collect(),
    }
}

impl ForgeRefresher {
    /// Refreshes the branch-level CI for `repo_path` (M75 T1/T4) and stores
    /// it in the production cache. A remote push flips the status without
    /// any local change (A1) because the forge resolves the branch's remote
    /// head server-side; a detached HEAD answers `unknown` honestly (T4)
    /// and a branch without upstream falls back to the default branch.
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses or the repository
    /// carries no forge remote.
    pub async fn refresh_branch_ci(&self, repo_path: &Path) -> anyhow::Result<BranchCi> {
        let repo = gix::discover(repo_path)?;
        let Some(raw_url) = crate::status::read_default_remote_url(&repo) else {
            anyhow::bail!("repository carries no forge remote");
        };
        // M79: Azure DevOps remotes parse through the four-segment shapes
        // the registry teaches.
        let Some(repo_ref) = crate::forge_registry::parse_remote_for_registry(&raw_url) else {
            anyhow::bail!("remote '{raw_url}' is not a forge repository");
        };
        let source = resolve_branch_source(repo_path)?;
        let branch = match source {
            BranchSource::Detached => {
                // T4: no resolvable branch — an honest unknown, never a
                // guess (INV-15); the default branch's CI stays visible
                // through `main_ci_status`.
                let ci = BranchCi {
                    branch: String::new(),
                    state: CiState::Unknown,
                    head_sha: String::new(),
                    failing_checks: Vec::new(),
                };
                if let Ok(mut entries) = ci_cache().entries.lock() {
                    let now = Instant::now();
                    entries.insert(
                        repo_path.to_string_lossy().into_owned(),
                        CiEntry {
                            ci: ci.clone(),
                            fetched_at: now,
                            last_activity: now,
                        },
                    );
                }
                // The detached answer is a local, honest resolution (no
                // network): the field's freshness records a success.
                crate::forge_freshness::record_success(
                    crate::forge_freshness::Field::BranchCi,
                    &repo_path.to_string_lossy(),
                );
                return Ok(ci);
            }
            BranchSource::CheckedOut(branch) => branch,
            BranchSource::DefaultBranch => self
                .forge
                .default_branch(&repo_ref)
                .await
                .map_err(|err| anyhow::anyhow!("{err}"))?,
        };
        let repo_key = repo_path.to_string_lossy().into_owned();
        ci_cache()
            .refresh(&repo_key, &repo_ref, &branch, &self.forge)
            .await?;
        Self::cached_after_refresh(&repo_key)
    }

    /// The dependency-injected variant of [`ForgeRefresher::refresh_branch_ci`]
    /// (M75): callers that already resolved the [`ForgeRepoRef`] and hold a
    /// specific [`Forge`] (tests with a mock, the daemon with a per-host
    /// provider) refresh the same production cache explicitly.
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses.
    pub async fn refresh_branch_ci_with(
        &self,
        repo_path: &Path,
        repo_ref: &ForgeRepoRef,
        branch: &str,
        forge: &Arc<dyn Forge>,
    ) -> anyhow::Result<BranchCi> {
        let repo_key = repo_path.to_string_lossy().into_owned();
        ci_cache()
            .refresh(&repo_key, repo_ref, branch, forge)
            .await?;
        Self::cached_after_refresh(&repo_key)
    }

    /// Reads the just-refreshed entry back (the cache refresh and the read
    /// are one operation from the caller's point of view).
    fn cached_after_refresh(repo_key: &str) -> anyhow::Result<BranchCi> {
        let entries = ci_cache()
            .entries
            .lock()
            .map_err(|_| anyhow::anyhow!("branch CI cache lock poisoned after refresh"))?;
        entries
            .get(repo_key)
            .map(|entry| entry.ci.clone())
            .ok_or_else(|| anyhow::anyhow!("branch CI cache entry vanished after refresh"))
    }
}
