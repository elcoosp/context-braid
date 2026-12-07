//! The forge refresh worker (M73 T1/T4 wire-up, `docs/milestones/M73.md`):
//! the H-031 receipt cache from the former `forge_stub.rs`, now driven by
//! the async [`Forge`] client instead of the `gh api graphql` subprocess.
//!
//! Invariants carried over from M0 H-031: the cache entry stays fresh for
//! two minutes regardless of HEAD movement, last-good data survives failed
//! refreshes, and the inflight set is bounded (INV-13). The worker thread
//! owns a private single-thread runtime so the sync call sites in
//! [`crate::status`] never block the daemon's Tokio runtime (INV-01).

use crate::forge::{Forge, parse_remote};
use crate::forge_github::GithubForge;
use braid_model::MergedPr;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// Public receipt shape consumed by the dashboard (unchanged M73 contract).
pub type MergedPrReceipt = (String, Vec<MergedPr>, String);

/// H-031: receipts stay fresh for two minutes regardless of HEAD movement.
const RECEIPT_TTL: Duration = Duration::from_secs(120);
/// H-031: bounded background worker pool (deduplicated inflight fetches).
const MAX_INFLIGHT: usize = 8;
/// INV-13: the per-host provider cache holds a bounded number of hosts.
const HOST_CACHE_CAP: usize = 32;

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
/// H-031: entries stay valid for [`RECEIPT_TTL`] even when HEAD moved (the
/// fetch is re-triggered, but the last-good data keeps being served), and
/// failed refreshes never wipe last-good receipts.
#[must_use]
pub fn cached_pr_receipts(repo_path: &str) -> Option<MergedPrReceipt> {
    pr_cache()
        .lock()
        .ok()
        .and_then(|guard| guard.get(repo_path).cloned())
        .filter(|(_sha, _prs, _ci, fetched_at)| fetched_at.elapsed() < RECEIPT_TTL)
        .map(|(sha, prs, ci, _ts)| (sha, prs, ci))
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
/// the merged receipts and the branch CI rollup.
pub struct ForgeRefresher {
    forge: Arc<dyn Forge>,
}

impl ForgeRefresher {
    /// A refresher over any [`Forge`] implementation (tests inject a mock;
    /// production uses [`GithubForge`]).
    #[must_use]
    pub fn new(forge: Arc<dyn Forge>) -> Self {
        Self { forge }
    }

    /// Refreshes the receipts + default-branch CI for the repository at
    /// `repo_path` and stores them in the H-031 cache. Last-good data is
    /// only replaced on a successful fetch (H-031).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses or the remote
    /// does not resolve to a forge repository.
    pub async fn refresh(&self, repo_path: &Path) -> anyhow::Result<MergedPrReceipt> {
        let repo = gix::discover(repo_path)?;
        let Some(raw_url) = crate::status::read_default_remote_url(&repo) else {
            anyhow::bail!("repository carries no forge remote");
        };
        let Some(repo_ref) = parse_remote(&raw_url) else {
            anyhow::bail!("remote '{raw_url}' is not a forge repository");
        };
        let head_sha = repo
            .head_id()
            .map_or_else(|_| String::new(), |id| id.to_hex_with_len(7).to_string());

        let info = self
            .forge
            .repo_info(&repo_ref)
            .await
            .map_err(|err| anyhow::anyhow!("{err}"))?;
        let branch = info.default_branch;
        let prs = self
            .forge
            .pull_requests(&repo_ref, &branch)
            .await
            .map_err(|err| anyhow::anyhow!("{err}"))?;
        let ci_status = self
            .forge
            .branch_checks(&repo_ref, &branch)
            .await
            .map_err(|err| anyhow::anyhow!("{err}"))?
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

/// The production provider cache: one [`GithubForge`] per API host (GHES
/// hosts keep their own base and their own `ETag` store; INV-13 bounded).
fn forge_for_host(host: &str) -> Arc<dyn Forge> {
    static HOSTS: OnceLock<Mutex<HashMap<String, Arc<dyn Forge>>>> = OnceLock::new();
    let hosts = HOSTS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(map) = hosts.lock()
        && let Some(forge) = map.get(host)
    {
        return Arc::clone(forge);
    }
    let base = if host == "github.com" {
        "https://api.github.com".to_string()
    } else {
        format!("https://{host}/api/v3")
    };
    let forge: Arc<dyn Forge> = Arc::new(GithubForge::new(&base));
    if let Ok(mut map) = hosts.lock() {
        if map.len() >= HOST_CACHE_CAP {
            map.clear();
        }
        map.insert(host.to_string(), Arc::clone(&forge));
    }
    forge
}

/// One queued refresh job.
struct RefreshJob {
    repo_path: PathBuf,
    head_sha: String,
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
        runtime.block_on(async move {
            let host = forge_host_for(&repo_path);
            let refresher = ForgeRefresher::new(forge_for_host(&host));
            if refresher.refresh(&repo_path).await.is_err() {
                // H-031: a failed refresh keeps the last-good receipts; the
                // next TTL expiry re-triggers the fetch.
            }
        });
        if let Ok(mut set) = pr_inflight().lock() {
            set.remove(&format!("{display}@{}", job.head_sha));
        }
    }
}

/// The remote host for the repository (empty when it has no forge remote —
/// the refresh then bails inside the worker).
fn forge_host_for(repo_path: &Path) -> String {
    let Ok(repo) = gix::discover(repo_path) else {
        return String::new();
    };
    crate::status::read_default_remote_url(&repo)
        .and_then(|url| parse_remote(&url))
        .map_or_else(String::new, |parsed| parsed.host)
}

/// Spawns the deduplicated background forge worker that refreshes the
/// merged-PR list and default-branch CI rollup for `repo_path` at
/// `head_sha` through the M73 client (no subprocess anywhere).
pub fn trigger_async_pr_fetch(repo_path: PathBuf, head_sha: String) {
    static SENDER: OnceLock<std::sync::mpsc::Sender<RefreshJob>> = OnceLock::new();
    let sender = SENDER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<RefreshJob>();
        std::thread::Builder::new()
            .name("forge-refresher".to_string())
            .spawn(move || worker_loop(&rx))
            .ok();
        tx
    });

    let key = format!("{}@{}", repo_path.display(), head_sha);
    if let Ok(mut set) = pr_inflight().lock() {
        if set.contains(&key) || set.len() >= MAX_INFLIGHT {
            return;
        }
        set.insert(key.clone());
    }
    if sender
        .send(RefreshJob {
            repo_path,
            head_sha,
        })
        .is_err()
    {
        // The worker is gone (shutdown): release the inflight slot.
        if let Ok(mut set) = pr_inflight().lock() {
            set.remove(&key);
        }
    }
}
