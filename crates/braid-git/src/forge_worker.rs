//! The forge refresh worker (M73 T1/T4 wire-up, `docs/milestones/M73.md`):
//! the H-031 receipt cache from the former `forge_stub.rs`, now driven by
//! the async [`Forge`] client instead of the `gh api graphql` subprocess.
//!
//! Invariants carried over from M0 H-031: the cache entry stays fresh for
//! two minutes regardless of HEAD movement, last-good data survives failed
//! refreshes, and the inflight set is bounded (INV-13). The worker thread
//! owns a private single-thread runtime so the sync call sites in
//! [`crate::status`] never block the daemon's Tokio runtime (INV-01).

mod pr;

pub use self::pr::{
    PrCache, cached_branch_pr, cached_branch_pr_events, pr_event_payloads, pr_payload,
};

use crate::forge::{BranchCi, CiState, Forge, ForgeRepoRef};
use crate::forge_registry::ForgeHostOverrides;
use braid_model::{BranchCiPayload, MergedPr};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::RwLock;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

pub use crate::forge_runs::cached_ci_run_events;

/// Public receipt shape consumed by the dashboard (unchanged M73 contract).
pub type MergedPrReceipt = (String, Vec<MergedPr>, String);

/// H-031: receipts stay fresh for two minutes regardless of HEAD movement.
const RECEIPT_TTL: Duration = Duration::from_secs(120);
/// H-031: bounded background worker pool (deduplicated inflight fetches).
const MAX_INFLIGHT: usize = 8;
/// INV-13: the per-host provider cache holds a bounded number of hosts.
const HOST_CACHE_CAP: usize = 32;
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

/// Cache entry: `(head_sha, merged_prs, ci_status, fetched_at)`.
type CacheEntry = (String, Vec<MergedPr>, String, Instant);
type MergedPrCacheMap = HashMap<String, CacheEntry>;

fn pr_cache() -> &'static Mutex<MergedPrCacheMap> {
    static CACHE: OnceLock<Mutex<MergedPrCacheMap>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn pr_inflight() -> &'static Mutex<HashSet<String>> {
    static INFLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    INFLIGHT.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Reads the cached merged PRs and default-branch CI status for
/// `repo_path`.
///
/// M77 A2 (`docs/milestones/M77.md`): the read serves **last-good data at
/// any age** — past the [`RECEIPT_TTL`] the answer stays visible with the
/// [`receipts_stale`] indicator, and a failed refresh never wipes it (the
/// H-031 contract, now observable). Freshness is a separate question:
/// [`receipts_fresh`] decides the re-trigger, [`receipts_stale`] the
/// honest display.
#[must_use]
pub fn cached_pr_receipts(repo_path: &str) -> Option<MergedPrReceipt> {
    pr_cache()
        .lock()
        .ok()
        .and_then(|guard| guard.get(repo_path).cloned())
        .map(|(sha, prs, ci, _ts)| (sha, prs, ci))
}

/// M77 A2: whether `repo_path`'s receipts are last-good data served past
/// the TTL — `false` while fresh and when nothing was fetched yet.
#[must_use]
pub fn receipts_stale(repo_path: &str) -> bool {
    pr_cache()
        .lock()
        .ok()
        .and_then(|guard| guard.get(repo_path).cloned())
        .is_some_and(|(_, _, _, fetched_at)| fetched_at.elapsed() >= RECEIPT_TTL)
}

/// Whether the cache entry for `repo_path` is still fresh enough to skip a
/// background refresh (H-031 TTL independent of HEAD).
#[must_use]
pub fn receipts_fresh(repo_path: &str) -> bool {
    pr_cache()
        .lock()
        .ok()
        .and_then(|guard| guard.get(repo_path).cloned())
        .is_some_and(|(_, _, _, fetched_at)| fetched_at.elapsed() < RECEIPT_TTL)
}

/// The injectable refresher (M73 T1): resolves the default branch through
/// the provider (A2 — the old query was hard-wired to `main`), then pulls
/// the merged receipts and the branch CI rollup. `forge` is `pub(crate)`:
/// the M81 run monitor (`crate::forge_runs`) refreshes through the same
/// provider.
pub struct ForgeRefresher {
    pub(crate) forge: Arc<dyn Forge>,
}

impl ForgeRefresher {
    /// A refresher over any [`Forge`] implementation (tests inject a mock;
    /// production uses the registry's providers (M78 T3)]).
    #[must_use]
    pub fn new(forge: Arc<dyn Forge>) -> Self {
        Self { forge }
    }

    /// Refreshes the receipts + default-branch CI for the repository at
    /// `repo_path` and stores them in the H-031 cache. Last-good data is
    /// only replaced on a successful fetch (H-031).
    ///
    /// M88 T1: the receipts field's freshness records the outcome — a
    /// success re-arms the live window, a failure degrades the displayed
    /// state (never the data, A1) and arms the backoff window (T2).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses or the remote
    /// does not resolve to a forge repository.
    pub async fn refresh(&self, repo_path: &Path) -> anyhow::Result<MergedPrReceipt> {
        let result = self.refresh_inner(repo_path).await;
        let key = repo_path.to_string_lossy().into_owned();
        match &result {
            Ok(_) => crate::forge_freshness::record_success(
                crate::forge_freshness::Field::Receipts,
                &key,
            ),
            Err(err) => crate::forge_freshness::record_failure(
                crate::forge_freshness::Field::Receipts,
                &key,
                err,
            ),
        }
        result
    }

    /// The refresh body ([`Self::refresh`] wraps it with the M88
    /// freshness recording).
    async fn refresh_inner(&self, repo_path: &Path) -> anyhow::Result<MergedPrReceipt> {
        let repo = gix::discover(repo_path)?;
        let Some(raw_url) = crate::status::read_default_remote_url(&repo) else {
            anyhow::bail!("repository carries no forge remote");
        };
        // M79: Azure DevOps remotes parse through the four-segment shapes
        // the registry teaches.
        let Some(repo_ref) = crate::forge_registry::parse_remote_for_registry(&raw_url) else {
            anyhow::bail!("remote '{raw_url}' is not a forge repository");
        };
        let head_sha = repo
            .head_id()
            .map_or_else(|_| String::new(), |id| id.to_hex_with_len(7).to_string());

        let info = self
            .forge
            .repo_info(&repo_ref)
            .await
            .map_err(anyhow::Error::new)?;
        let branch = info.default_branch;
        let prs = self
            .forge
            .pull_requests(&repo_ref, &branch)
            .await
            .map_err(anyhow::Error::new)?;
        let ci_status = self
            .forge
            .branch_checks(&repo_ref, &branch)
            .await
            .map_err(anyhow::Error::new)?
            .state;

        let receipt: MergedPrReceipt = (head_sha.clone(), prs.clone(), ci_status.clone());
        store_receipts(&repo_path.to_string_lossy(), head_sha, prs, ci_status);
        Ok(receipt)
    }
}

/// Stores one successful refresh (H-031: last-good replacement only).
fn store_receipts(repo_key: &str, head_sha: String, prs: Vec<MergedPr>, ci_status: String) {
    if let Ok(mut cache) = pr_cache().lock() {
        cache.insert(
            repo_key.to_string(),
            (head_sha, prs, ci_status, Instant::now()),
        );
    }
}

// ---------------------------------------------------------------------------
// M75 — branch-level CI status (`docs/milestones/M75.md`)
// ---------------------------------------------------------------------------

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
pub(crate) enum BranchSource {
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
pub(crate) fn resolve_branch_source(repo_path: &Path) -> anyhow::Result<BranchSource> {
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

/// The production provider cache: one provider instance per API host (M78
/// T3: GitHub and GitLab hosts each keep their own base and their own
/// `ETag` store; INV-13 bounded).
fn host_cache() -> &'static Mutex<HashMap<String, Arc<dyn Forge>>> {
    static HOSTS: OnceLock<Mutex<HashMap<String, Arc<dyn Forge>>>> = OnceLock::new();
    HOSTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The daemon-supplied per-host provider overrides (M78 T3: the `[forge]`
/// config section rides the registry). Empty until the config watcher
/// publishes one.
fn host_overrides() -> &'static RwLock<ForgeHostOverrides> {
    static OVERRIDES: OnceLock<RwLock<ForgeHostOverrides>> = OnceLock::new();
    OVERRIDES.get_or_init(|| RwLock::new(ForgeHostOverrides::default()))
}

/// Publishes the per-host provider overrides from the `[forge]` config
/// section (M78 T3, `docs/milestones/M78.md`: "Provider autodetection from
/// remotes with per-host overrides in config"). Subsequent host lookups
/// resolve through the registry; the bounded provider cache resets so a
/// re-configured host rebuilds with its new provider.
pub fn set_forge_host_overrides(overrides: ForgeHostOverrides) {
    if let Ok(mut guard) = host_overrides().write() {
        *guard = overrides;
    }
    if let Ok(mut map) = host_cache().lock() {
        map.clear();
    }
}

/// The cached provider one parsed remote answers with (M79): the registry
/// scopes the provider by the ref — Azure DevOps needs the `org/project`
/// pair its four-segment remotes carry — and the cache keys on the host
/// for the host-scoped APIs, `host/owner/repo` for Azure (INV-13 bounded).
fn forge_for_ref(parsed: &ForgeRepoRef) -> Arc<dyn Forge> {
    let overrides = host_overrides()
        .read()
        .map_or_else(|_| ForgeHostOverrides::default(), |guard| guard.clone());
    let cache_key = if crate::forge_registry::provider_kind_for_host(&parsed.host, &overrides)
        == crate::forge_registry::ForgeProviderKind::AzureDevOps
    {
        format!("{}/{}/{}", parsed.host, parsed.owner, parsed.repo)
    } else {
        parsed.host.clone()
    };
    if let Ok(map) = host_cache().lock()
        && let Some(forge) = map.get(&cache_key)
    {
        return Arc::clone(forge);
    }
    let forge = crate::forge_registry::forge_for_remote(parsed, &overrides);
    if let Ok(mut map) = host_cache().lock() {
        if map.len() >= HOST_CACHE_CAP {
            map.clear();
        }
        map.insert(cache_key, Arc::clone(&forge));
    }
    forge
}

/// One queued refresh job (M77 T1: no HEAD component — the receipts
/// refresh rides the TTL, whatever the local commit does).
struct RefreshJob {
    repo_path: PathBuf,
}

/// The worker thread's job loop: a private runtime consumes bounded
/// refresh jobs and feeds the H-031 cache.
fn worker_loop(receiver: &Receiver<RefreshJob>) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    while let Ok(job) = receiver.recv() {
        let repo_path = job.repo_path.clone();
        let display = repo_path.display().to_string();
        let key = display.clone();
        runtime.block_on(async move {
            // M79: the provider is scoped by the parsed remote ref — Azure
            // DevOps remotes carry the org/project pair the bare host
            // string cannot scope.
            if let Some(parsed) = forge_ref_for(&repo_path) {
                let refresher = ForgeRefresher::new(forge_for_ref(&parsed));
                // M88 T2: each field refreshes only when its own gate is
                // due — a healthy success rides the TTL, a failed one its
                // backoff window; the offline setting refuses everything.
                let due = |field: crate::forge_freshness::Field| {
                    crate::forge_freshness::tracker().refresh_due(&key, field)
                };
                if due(crate::forge_freshness::Field::Receipts)
                    && refresher.refresh(&repo_path).await.is_err()
                {
                    // H-031: a failed refresh keeps the last-good receipts;
                    // the freshness tracker arms the backoff window.
                }
                // M75 T1: the branch CI rides the same refresh cycle so a push
                // flips the status without any local change (A1).
                if due(crate::forge_freshness::Field::BranchCi)
                    && refresher.refresh_branch_ci(&repo_path).await.is_err()
                {
                    // Same last-good contract; the tracker records the failure.
                }
                // M76 T3: the branch's PR rides the same cycle; the derived
                // events surface through the dashboard's notification seam.
                if due(crate::forge_freshness::Field::BranchPr)
                    && refresher.refresh_pr(&repo_path).await.is_err()
                {
                    // Same last-good contract; the tracker records the failure.
                }
            }
        });
        if let Ok(mut set) = pr_inflight().lock() {
            set.remove(&display);
        }
    }
}

/// The parsed remote ref for the repository (`None` when it has no forge
/// remote — the refresh then bails inside the worker). Azure DevOps
/// remotes parse through the M79 four-segment shapes.
fn forge_ref_for(repo_path: &Path) -> Option<ForgeRepoRef> {
    let repo = gix::discover(repo_path).ok()?;
    let url = crate::status::read_default_remote_url(&repo)?;
    crate::forge_registry::parse_remote_for_registry(&url)
}

/// Spawns the deduplicated background forge worker that refreshes the
/// merged-PR list and default-branch CI rollup for `repo_path` through the
/// M73 client (no subprocess anywhere). M77 A1: the trigger is TTL-driven,
/// not HEAD-gated — a merge on the forge shows up within two minutes
/// without any local activity. M88 T2: the "work offline" setting refuses
/// to even queue a job (last-good data stays visible, nothing dials out).
pub fn trigger_async_pr_fetch(repo_path: PathBuf) {
    static SENDER: OnceLock<std::sync::mpsc::Sender<RefreshJob>> = OnceLock::new();
    // M88 T2: the "work offline" setting refuses to even queue a job.
    if crate::forge_freshness::forge_offline() {
        return;
    }
    let sender = SENDER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<RefreshJob>();
        std::thread::Builder::new()
            .name("forge-refresher".to_string())
            .spawn(move || worker_loop(&rx))
            .ok();
        tx
    });

    let key = repo_path.display().to_string();
    if let Ok(mut set) = pr_inflight().lock() {
        if set.contains(&key) || set.len() >= MAX_INFLIGHT {
            return;
        }
        set.insert(key.clone());
    }
    if sender.send(RefreshJob { repo_path }).is_err() {
        // The worker is gone (shutdown): release the inflight slot.
        if let Ok(mut set) = pr_inflight().lock() {
            set.remove(&key);
        }
    }
}

/// M77 A1: re-triggers the receipts refresh when the entry is past its TTL
/// — cheap (one mutex check) so `git_repo_stats` calls it on every
/// fingerprint cache hit, which is what makes a forge-side merge visible
/// within two minutes without local activity. M88 T2: the gate consults
/// the freshness tracker first — offline fields and backed-off failures
/// are never re-attempted (A1: no repeated error surfaces).
pub fn refresh_receipts_if_due(repo_path: &Path) {
    let key = repo_path.to_string_lossy();
    if !crate::forge_freshness::refresh_receipts_allowed(&key) {
        return;
    }
    if !receipts_fresh(&key) {
        trigger_async_pr_fetch(repo_path.to_path_buf());
    }
}
